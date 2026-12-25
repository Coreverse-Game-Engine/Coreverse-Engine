//! Deferred commands: recorded now, applied later, in order.

use ecs::{CommandFailure, Commands, Entity, EntityTarget, With, World};
use event::EventBus;
use object_system::conformance::{Health, Label, Marker, fixture_registry};
use object_system::data::capture;
use object_system::events::{ComponentAdded, ComponentRemoved, ObjectCreated, ObjectDestroyed};
use object_system::{ObjectDesc, ObjectId, ObjectUuid, Scene, SceneError};
use reflection::{Reflect, Typed};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_command_tests::Position")]
struct Position {
    x: i32,
}

fn key<T: Typed>() -> reflection::TypeKey {
    T::static_type_info().key()
}

#[test]
fn changes_found_during_a_query_are_applied_after_it() {
    let mut world = World::new();
    let entities: Vec<Entity> = (0..10)
        .map(|n| {
            let e = world.spawn();
            world
                .insert(
                    e,
                    Health {
                        current: n - 5,
                        max: 10,
                    },
                )
                .unwrap();
            e
        })
        .collect();

    let mut commands = Commands::new();
    for (entity, health) in world.query::<(Entity, &Health)>() {
        if health.current <= 0 {
            commands.entity(entity).despawn();
        } else {
            commands.entity(entity).insert(Marker);
        }
    }
    assert_eq!(commands.len(), 10);
    assert_eq!(
        world.len(),
        10,
        "nothing happens until the queue is applied"
    );

    let report = world.apply_commands(&mut commands);
    assert!(report.is_ok(), "{:?}", report.errors());
    assert_eq!(report.command_count(), 10);
    assert!(commands.is_empty(), "applying empties the queue");
    assert_eq!(world.len(), 4);
    for (n, &e) in entities.iter().enumerate() {
        assert_eq!(world.contains(e), n > 5, "{n}");
        if n > 5 {
            assert!(world.has::<Marker>(e).unwrap());
        }
    }
    world.check_integrity().unwrap();
}

#[test]
fn a_spawned_entity_is_found_through_its_handle() {
    let mut world = World::new();
    let mut commands = Commands::new();
    let first = commands
        .spawn_desc(ObjectDesc::new("first"))
        .insert(Health { current: 1, max: 2 })
        .insert(Label("a".into()))
        .pending()
        .unwrap();
    let second = commands.spawn().insert(Marker).pending().unwrap();
    assert_ne!(first, second);

    let report = world.apply_commands(&mut commands);
    assert!(report.is_ok());
    let (a, b) = (
        report.entity(first).unwrap(),
        report.entity(second).unwrap(),
    );
    assert_eq!(report.spawned(), [Some(a), Some(b)]);
    assert_eq!(world.name(a.into()).unwrap(), "first");
    assert_eq!(world.get::<Health>(a).unwrap().max, 2);
    assert!(world.has::<Marker>(b).unwrap() && !world.has::<Marker>(a).unwrap());
}

#[test]
fn commands_run_in_the_order_they_were_recorded() {
    let mut world = World::new();
    let e = world.spawn();
    world.insert(e, Marker).unwrap();

    let mut commands = Commands::new();
    commands
        .entity(e)
        .remove::<Marker>()
        .insert(Health { current: 1, max: 1 })
        .insert(Marker)
        .set_name("a")
        .set_name("b");
    let report = world.apply_commands(&mut commands);
    assert!(report.is_ok());
    assert!(world.has::<Marker>(e).unwrap() && world.has::<Health>(e).unwrap());
    assert_eq!(world.name(e.into()).unwrap(), "b");

    // Despawn, then use the entity again: the later commands fail, the ones after them still run.
    let other = world.spawn();
    commands.entity(e).despawn().insert(Label("late".into()));
    commands.entity(other).insert(Marker);
    let report = world.apply_commands(&mut commands);
    assert_eq!(report.errors().len(), 1);
    assert_eq!(report.errors()[0].index, 1);
    assert_eq!(
        report.errors()[0].failure,
        CommandFailure::Scene(SceneError::UnknownObject { object: e.into() })
    );
    assert!(!world.contains(e));
    assert!(
        world.has::<Marker>(other).unwrap(),
        "a failed command does not stop the queue"
    );
}

#[test]
fn a_new_entity_can_be_given_a_parent_that_is_new_too() {
    let mut world = World::new();
    let mut commands = Commands::new();
    // The child is recorded first, so it is spawned before its parent: the parent link is a later command.
    let child = commands.spawn_desc(ObjectDesc::new("child")).id();
    let parent = commands.spawn_desc(ObjectDesc::new("parent")).id();
    commands.entity(child).set_parent(parent);
    let grandchild = commands.spawn_desc(ObjectDesc::new("grandchild")).id();
    commands
        .entity(grandchild)
        .set_parent(child)
        .set_enabled(false);

    let report = world.apply_commands(&mut commands);
    assert!(report.is_ok(), "{:?}", report.errors());
    let [c, p, g] = [0, 1, 2].map(|i| report.spawned()[i].unwrap());
    assert_eq!(world.parent(c.into()).unwrap(), Some(p.into()));
    assert_eq!(world.parent(g.into()).unwrap(), Some(c.into()));
    assert!(!world.is_enabled(g.into()).unwrap());
    assert_eq!(world.roots(), vec![ObjectId::from(p)]);

    // Making the parent a child of its descendant is refused, like anywhere else.
    commands.entity(p).set_parent(g);
    commands.entity(g).clear_parent();
    let report = world.apply_commands(&mut commands);
    assert_eq!(report.errors().len(), 1);
    assert!(matches!(
        report.errors()[0].failure,
        CommandFailure::Scene(SceneError::HierarchyCycle { .. })
    ));
    assert_eq!(world.parent(g.into()).unwrap(), None);
}

#[test]
fn a_failed_spawn_fails_the_commands_that_depend_on_it() {
    let mut world = World::new();
    let taken = ObjectUuid::new();
    world
        .spawn_desc(ObjectDesc::new("holder").with_uuid(taken))
        .unwrap();

    let mut commands = Commands::new();
    let doomed = commands
        .spawn_desc(ObjectDesc::new("duplicate").with_uuid(taken))
        .insert(Marker)
        .pending()
        .unwrap();
    let fine = commands.spawn().insert(Marker).pending().unwrap();
    let report = world.apply_commands(&mut commands);

    assert_eq!(report.entity(doomed), None);
    assert!(report.entity(fine).is_some());
    let failures: Vec<_> = report
        .errors()
        .iter()
        .map(|e| (e.index, &e.failure))
        .collect();
    assert_eq!(failures.len(), 2);
    assert_eq!(failures[0].0, 0);
    assert_eq!(
        failures[0].1,
        &CommandFailure::Scene(SceneError::DuplicateUuid { uuid: taken })
    );
    assert_eq!(
        (failures[1].0, failures[1].1),
        (1, &CommandFailure::TargetNotSpawned)
    );
    assert_eq!(
        world.len(),
        2,
        "the holder and the entity of the good spawn"
    );
}

#[test]
fn a_handle_belongs_to_one_queue_and_one_apply() {
    let mut world = World::new();
    let mut commands = Commands::new();
    let handle = commands.spawn().pending().unwrap();
    let report = world.apply_commands(&mut commands);
    assert!(report.entity(handle).is_some());

    // Used after its apply, the handle names nothing, even though the queue is the same object.
    commands.spawn();
    commands.entity(handle).insert(Marker);
    let second = world.apply_commands(&mut commands);
    assert_eq!(second.entity(handle), None);
    assert_eq!(second.errors().len(), 1);
    assert_eq!(second.errors()[0].failure, CommandFailure::TargetNotSpawned);
    assert_eq!(world.query::<&Marker>().count(), 0);

    // Used in another queue, it names nothing either.
    let mut other = Commands::new();
    other.spawn();
    let fresh = other.spawn().pending().unwrap();
    let mut third = Commands::new();
    third.entity(fresh).insert(Marker);
    let report = world.apply_commands(&mut third);
    assert_eq!(report.errors().len(), 1);
    assert_eq!(report.errors()[0].failure, CommandFailure::TargetNotSpawned);
    let applied = world.apply_commands(&mut other);
    assert_eq!(applied.entity(fresh).map(|e| world.contains(e)), Some(true));
    assert_eq!(
        report.entity(fresh),
        None,
        "a report only knows its own queue's handles"
    );
}

#[test]
fn custom_commands_and_empty_queues() {
    let mut world = World::new();
    let mut commands = Commands::new();
    assert!(commands.is_empty());
    let report = world.apply_commands(&mut commands);
    assert!(report.is_ok() && report.command_count() == 0 && report.spawned().is_empty());

    commands.custom(|world| {
        let e = world.spawn();
        world.insert(e, Marker)
    });
    commands.custom(|world| {
        world
            .despawn(Entity::new(999, 0))
            .map_err(|_| SceneError::NilUuid)
    });
    let report = world.apply_commands(&mut commands);
    assert_eq!(report.errors().len(), 1);
    assert_eq!(
        report.errors()[0].failure,
        CommandFailure::Scene(SceneError::NilUuid)
    );
    assert_eq!(world.query::<&Marker>().count(), 1);
    assert!(format!("{commands:?}").contains("Commands"));
}

#[test]
fn a_queue_can_be_filled_on_another_thread() {
    fn is_send<T: Send>() {}
    is_send::<Commands>();
    let mut world = World::new();
    let mut queues: Vec<Commands> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|n| {
                scope.spawn(move || {
                    let mut commands = Commands::new();
                    for i in 0..5 {
                        commands
                            .spawn_desc(ObjectDesc::new(format!("{n}.{i}")))
                            .insert(Position { x: n * 10 + i });
                    }
                    commands
                })
            })
            .collect();
        workers.into_iter().map(|w| w.join().unwrap()).collect()
    });
    // The queues are applied one after the other, so the result does not depend on how the threads ran.
    for queue in &mut queues {
        assert!(world.apply_commands(queue).is_ok());
    }
    let xs: Vec<i32> = world.query::<&Position>().map(|p| p.x).collect();
    assert_eq!(
        xs,
        (0..4)
            .flat_map(|n| (0..5).map(move |i| n * 10 + i))
            .collect::<Vec<_>>()
    );
}

#[test]
fn the_world_announces_the_changes_in_queue_order() {
    #[derive(Debug, PartialEq)]
    enum Seen {
        Created,
        Added(reflection::TypeKey),
        Removed(reflection::TypeKey),
        Destroyed,
    }
    let log: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let bus = EventBus::new();
    let subscriptions = {
        let (a, b, c, d) = (log.clone(), log.clone(), log.clone(), log.clone());
        vec![
            bus.subscribe(move |_: &ObjectCreated| a.lock().unwrap().push(Seen::Created)),
            bus.subscribe(move |e: &ComponentAdded| {
                b.lock().unwrap().push(Seen::Added(e.component))
            }),
            bus.subscribe(move |e: &ComponentRemoved| {
                c.lock().unwrap().push(Seen::Removed(e.component))
            }),
            bus.subscribe(move |_: &ObjectDestroyed| d.lock().unwrap().push(Seen::Destroyed)),
        ]
    };
    let mut world = World::new();
    world.set_event_bus(Some(bus));
    let mut commands = Commands::new();
    commands
        .spawn()
        .insert(Marker)
        .remove::<Marker>()
        .insert(Label("x".into()))
        .despawn();
    assert!(
        log.lock().unwrap().is_empty(),
        "recording announces nothing"
    );
    assert!(world.apply_commands(&mut commands).is_ok());
    assert_eq!(
        *log.lock().unwrap(),
        [
            Seen::Created,
            Seen::Added(key::<Marker>()),
            Seen::Removed(key::<Marker>()),
            Seen::Added(key::<Label>()),
            Seen::Destroyed
        ]
    );
    drop(subscriptions);
}

/// A small deterministic generator (xorshift64*), so a failing seed can be replayed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

/// The same random operations, done directly on one world and recorded as commands (applied in chunks) on
/// another, must give the same worlds, the same entities and the same number of failures.
fn run_against_direct(seed: u64, chunks: usize) {
    let registry = fixture_registry();
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut direct = World::new();
    let mut deferred = World::new();
    let mut commands = Commands::new();
    // For each entity ever made: its entity in the direct world, and how the commands name it.
    let mut targets: Vec<(Entity, EntityTarget)> = Vec::new();
    let (mut direct_failures, mut deferred_failures) = (0, 0);

    for chunk in 0..chunks {
        for _ in 0..(1 + rng.below(30)) {
            let choice = rng.below(100);
            if targets.is_empty() || choice < 20 {
                let name = format!("{chunk}.{}", targets.len());
                // One persistent id for both worlds, or the scene data could never be equal.
                let uuid = ObjectUuid::from_uuid(uuid::Uuid::from_u128(targets.len() as u128 + 1));
                let desc = ObjectDesc::new(name).with_uuid(uuid);
                let entity = direct.spawn_desc(desc.clone()).unwrap();
                let pending = commands.spawn_desc(desc).pending().unwrap();
                targets.push((entity, pending.into()));
                continue;
            }
            let (entity, target) = targets[rng.below(targets.len())];
            let (other, other_target) = targets[rng.below(targets.len())];
            let n = rng.next();
            let kind = rng.below(3);
            let health = Health {
                current: n as i32,
                max: 3,
            };
            let label = Label(format!("l{}", n % 100));
            let failed = |r: Result<(), SceneError>| usize::from(r.is_err());
            match choice {
                20..=44 => {
                    direct_failures += match kind {
                        0 => failed(direct.insert(entity, health.clone())),
                        1 => failed(direct.insert(entity, label.clone())),
                        _ => failed(direct.insert(entity, Marker)),
                    };
                    let mut c = commands.entity(target);
                    match kind {
                        0 => c.insert(health),
                        1 => c.insert(label),
                        _ => c.insert(Marker),
                    };
                }
                45..=59 => {
                    direct_failures += match kind {
                        0 => failed(direct.remove::<Health>(entity)),
                        1 => failed(direct.remove::<Label>(entity)),
                        _ => failed(direct.remove::<Marker>(entity)),
                    };
                    let mut c = commands.entity(target);
                    match kind {
                        0 => c.remove::<Health>(),
                        1 => c.remove::<Label>(),
                        _ => c.remove::<Marker>(),
                    };
                }
                60..=67 => {
                    direct_failures += failed(direct.despawn(entity));
                    commands.entity(target).despawn();
                }
                68..=79 => {
                    direct_failures += failed(Scene::set_parent(
                        &mut direct,
                        entity.into(),
                        Some(other.into()),
                    ));
                    commands.entity(target).set_parent(other_target);
                }
                80..=84 => {
                    direct_failures += failed(Scene::set_parent(&mut direct, entity.into(), None));
                    commands.entity(target).clear_parent();
                }
                85..=92 => {
                    direct_failures += failed(Scene::set_name(
                        &mut direct,
                        entity.into(),
                        &format!("n{}", n % 7),
                    ));
                    commands.entity(target).set_name(format!("n{}", n % 7));
                }
                _ => {
                    direct_failures +=
                        failed(Scene::set_enabled(&mut direct, entity.into(), (n & 1) == 0));
                    commands.entity(target).set_enabled((n & 1) == 0);
                }
            }
        }
        let report = deferred.apply_commands(&mut commands);
        deferred_failures += report.errors().len();
        for (entity, target) in &mut targets {
            if let EntityTarget::Pending(pending) = *target {
                let real = report.entity(pending).expect("spawns cannot fail here");
                assert_eq!(
                    real, *entity,
                    "seed {seed}, chunk {chunk}: the same entity ids"
                );
                *target = EntityTarget::Existing(real);
            }
        }
        assert_eq!(
            direct_failures, deferred_failures,
            "seed {seed}, chunk {chunk}"
        );
        direct.check_integrity().unwrap();
        deferred.check_integrity().unwrap();
        assert_eq!(
            capture(&direct, &registry).unwrap(),
            capture(&deferred, &registry).unwrap(),
            "seed {seed}, chunk {chunk}: the worlds differ"
        );
        assert_eq!(
            direct.query::<Entity>().collect::<Vec<_>>(),
            deferred.query::<Entity>().collect::<Vec<_>>(),
            "seed {seed}, chunk {chunk}: the order of a query differs"
        );
        assert_eq!(
            direct.query_filtered::<Entity, With<Health>>().count(),
            deferred.query_filtered::<Entity, With<Health>>().count()
        );
    }
}

#[test]
fn commands_do_what_the_same_operations_done_directly_do() {
    let (seeds, chunks) = if cfg!(miri) { (2, 5) } else { (30, 40) };
    for seed in 1..=seeds {
        run_against_direct(seed, chunks);
    }
}
