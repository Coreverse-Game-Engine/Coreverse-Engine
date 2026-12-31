//! Things that must hold when the world is pushed: a system that panics, hierarchies far deeper than any stack,
//! scene data that is not what it should be, and a long mixed run on a pool.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use ecs::{
    Changed, Entity, EventReader, EventWriter, GlobalTransform, Query, ResMut, SystemCommands,
    World,
};
use math::Vec3;
use object_system::conformance::{Health, Label, Marker, fixture_registry, register_fixtures};
use object_system::data::SceneDataError;
use object_system::{FrameContext, ObjectDesc, Scene, Transform};
use threading::{PoolConfig, ThreadPool, WorkerCount};

fn frame() -> FrameContext {
    FrameContext::default().next(0.0)
}

fn pool(workers: usize) -> ThreadPool {
    ThreadPool::new(PoolConfig::new().with_workers(WorkerCount::Exact(workers))).unwrap()
}

#[derive(Debug, Default)]
struct Armed(bool);

#[derive(Debug, Default)]
struct Ran(u32);

fn world_with_failing_system(pool: Option<Arc<ThreadPool>>) -> World {
    let mut world = World::new();
    world.set_thread_pool(pool);
    world.insert_resource(Armed(true));
    world.insert_resource(Ran(0));
    for index in 0..5 {
        let entity = world.spawn();
        world
            .insert(
                entity,
                Health {
                    current: index,
                    max: 10,
                },
            )
            .unwrap();
    }
    let schedule = world.schedule_mut();
    schedule.add_stage("update").unwrap();
    schedule
        .add_system("update", |mut commands: SystemCommands| {
            commands.spawn().insert(Marker);
        })
        .unwrap();
    schedule
        .add_system("update", |mut healths: Query<&mut Health>| {
            for mut health in &mut healths {
                health.current += 1;
            }
        })
        .unwrap();
    schedule
        .add_system("update", |mut armed: ResMut<Armed>| {
            if armed.0 {
                armed.0 = false;
                panic!("the system fails");
            }
        })
        .unwrap();
    schedule
        .add_system("update", |mut ran: ResMut<Ran>| ran.0 += 1)
        .unwrap();
    world
}

#[test]
fn a_panicking_system_does_not_cost_the_world_its_schedule_or_resources() {
    for workers in [None, Some(3)] {
        let pool = workers.map(|count| Arc::new(pool(count)));
        let mut world = world_with_failing_system(pool);
        let systems = world.schedule().system_count();
        let entities = world.len();

        let outcome = catch_unwind(AssertUnwindSafe(|| world.update(&frame())));
        assert!(outcome.is_err(), "the panic reaches the caller");

        // The schedule is back, the resources are there, the world is consistent.
        assert_eq!(world.schedule().system_count(), systems);
        assert!(world.resource::<Armed>().is_some());
        assert!(world.resource::<Ran>().is_some());
        world.check_integrity().unwrap();
        // The commands of the stage that failed were dropped, not applied.
        assert_eq!(world.len(), entities);

        // And the world carries on: the second run does not fail, and applies the commands.
        world.update(&frame()).unwrap();
        assert_eq!(world.len(), entities + 1);
        // Without a pool the systems of the wave run one after another and the panic stops the ones after it; on a
        // pool the others are already running and finish (see the next test). Either way the second run ran all.
        let ran_in_the_failed_frame = u32::from(workers.is_some());
        assert_eq!(
            world.resource::<Ran>().unwrap().0,
            1 + ran_in_the_failed_frame
        );
        assert!(world.last_schedule_report().is_some());
        world.check_integrity().unwrap();
    }
}

#[test]
fn a_panic_in_a_wave_with_other_systems_still_finishes_them() {
    // The other systems of the wave are not abandoned half way; the world is consistent afterwards.
    let pool = Arc::new(pool(3));
    let mut world = world_with_failing_system(Some(pool));
    let _ = catch_unwind(AssertUnwindSafe(|| world.update(&frame())));
    world.check_integrity().unwrap();
    for health in world.query::<&Health>() {
        assert!(
            health.current >= 1,
            "the system next to the failing one ran to the end"
        );
    }
}

// Deep hierarchies.

fn chain(world: &mut World, depth: usize) -> Vec<Entity> {
    let mut entities = Vec::with_capacity(depth);
    let mut parent: Option<Entity> = None;
    for _ in 0..depth {
        let mut desc = ObjectDesc::default();
        if let Some(parent) = parent {
            desc = desc.with_parent(parent.into());
        }
        let entity = world.spawn_desc(desc).unwrap();
        world
            .insert(
                entity,
                Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)),
            )
            .unwrap();
        entities.push(entity);
        parent = Some(entity);
    }
    entities
}

#[test]
fn a_hierarchy_far_deeper_than_a_stack_is_walked_without_recursion() {
    let depth = if cfg!(miri) { 60 } else { 100_000 };
    let mut world = World::new();
    let entities = chain(&mut world, depth);

    // Propagation: every object at once, then one change at the bottom, then one at the top.
    world.propagate_transforms().unwrap();
    let last = *entities.last().unwrap();
    assert_eq!(
        world.get::<GlobalTransform>(last).unwrap().translation().x,
        depth as f32
    );
    world.get_mut::<Transform>(last).unwrap().translation.x = 0.0;
    world.propagate_transforms().unwrap();
    assert_eq!(
        world.get::<GlobalTransform>(last).unwrap().translation().x,
        (depth - 1) as f32
    );
    world
        .get_mut::<Transform>(entities[0])
        .unwrap()
        .translation
        .x = 0.0;
    world.propagate_transforms().unwrap();
    assert_eq!(
        world.get::<GlobalTransform>(last).unwrap().translation().x,
        (depth - 2) as f32
    );
    // The same answer from the full walk and from the definition.
    let before = world.get::<GlobalTransform>(last).unwrap().matrix;
    world.propagate_transforms_full().unwrap();
    assert!(world.get::<GlobalTransform>(last).unwrap().matrix == before);
    assert!(world.compute_global_transform(last).unwrap().matrix == before);

    // The view.
    let view = world.hierarchy();
    assert_eq!(view.depth(last), Some(depth - 1));
    assert_eq!(view.root_of(last), Some(entities[0]));
    assert_eq!(view.descendants(entities[0]).count(), depth - 1);

    // Reparenting the bottom to the top and back, a cycle refused from the top.
    world
        .set_parent(last.into(), Some(entities[0].into()))
        .unwrap();
    assert!(
        world
            .set_parent(entities[0].into(), Some(entities[depth / 2].into()))
            .is_err()
    );

    // Saving, loading and despawning the whole thing.
    let registry = fixture_registry();
    let data = world.save_scene(&registry).unwrap();
    let mut copy = World::new();
    register_fixtures(&mut copy);
    copy.load_scene(&data, &registry).unwrap();
    assert_eq!(copy.len(), depth);
    world.despawn(entities[0]).unwrap();
    assert!(world.is_empty());
    world.check_integrity().unwrap();
}

#[test]
fn many_children_of_one_parent_are_handled() {
    let count = if cfg!(miri) { 200 } else { 20_000 };
    let mut world = World::new();
    let parent = world.spawn();
    for _ in 0..count {
        world
            .spawn_desc(ObjectDesc::default().with_parent(parent.into()))
            .unwrap();
    }
    assert_eq!(world.hierarchy().children(parent).len(), count);
    world.despawn(parent).unwrap();
    assert!(world.is_empty());
    world.check_integrity().unwrap();
}

// Scene data that is not what it should be.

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

fn mutate(rng: &mut Rng, text: &[u8]) -> Vec<u8> {
    let mut bytes = text.to_vec();
    for _ in 0..=rng.below(4) {
        if bytes.is_empty() {
            break;
        }
        match rng.below(7) {
            0 => {
                let at = rng.below(bytes.len());
                bytes[at] = rng.next() as u8;
            }
            1 => {
                let at = rng.below(bytes.len());
                bytes.truncate(at);
            }
            2 => {
                let at = rng.below(bytes.len());
                bytes.remove(at);
            }
            3 => {
                let from = rng.below(bytes.len());
                let to = (from + rng.below(40)).min(bytes.len());
                let piece = bytes[from..to].to_vec();
                let at = rng.below(bytes.len());
                bytes.splice(at..at, piece);
            }
            4 => {
                // A digit becomes another digit or a sign: numbers out of range, negative lengths.
                if let Some(at) = bytes.iter().position(|b| b.is_ascii_digit()) {
                    bytes[at] = b"9-0e+"[rng.below(5)];
                }
            }
            5 => {
                let at = rng.below(bytes.len());
                bytes.insert(at, b"\"{}[],:"[rng.below(7)]);
            }
            _ => {
                // The same object twice: a persistent id that is taken.
                let at = rng.below(bytes.len());
                let piece = b"{\"uuid\":\"00000000-0000-0000-0000-000000000001\"}".to_vec();
                bytes.splice(at..at, piece);
            }
        }
    }
    bytes
}

#[test]
fn damaged_scene_text_is_refused_without_a_panic_and_without_a_trace() {
    let registry = fixture_registry();
    let mut original = World::new();
    register_fixtures(&mut original);
    let root = original.spawn_desc(ObjectDesc::new("root")).unwrap();
    original
        .insert(root, Health { current: 3, max: 9 })
        .unwrap();
    original.insert(root, Label("hello".into())).unwrap();
    for index in 0..4 {
        let child = original
            .spawn_desc(ObjectDesc::new(format!("child {index}")).with_parent(root.into()))
            .unwrap();
        original.insert(child, Marker).unwrap();
        original
            .insert(
                child,
                Transform::from_translation(Vec3::new(index as f32, 0.0, 0.0)),
            )
            .unwrap();
    }
    let text = original.save_scene_json(&registry).unwrap();

    let mut world = World::new();
    register_fixtures(&mut world);
    world.spawn_desc(ObjectDesc::new("already here")).unwrap();
    let before = world.save_scene(&registry).unwrap();
    let archetypes = world.archetype_count();

    let mut rng = Rng(0x5EED_1234_ABCD_9876);
    let (mut refused, mut accepted) = (0, 0);
    for _ in 0..(if cfg!(miri) { 12 } else { 600 }) {
        let damaged = String::from_utf8_lossy(&mutate(&mut rng, text.as_bytes())).into_owned();
        // Loaded into a fresh copy of the starting world each time.
        let mut target = World::new();
        register_fixtures(&mut target);
        target.spawn_desc(ObjectDesc::new("already here")).unwrap();
        match target.load_scene_json(&damaged, &registry) {
            Err(_) => {
                refused += 1;
                // Nothing of it is left: not an object, not an archetype.
                assert_eq!(target.len(), 1, "{damaged}");
                assert_eq!(target.archetype_count(), archetypes, "{damaged}");
                let _ = target.save_scene(&registry).unwrap();
            }
            Ok(created) => {
                accepted += 1;
                assert_eq!(target.len(), 1 + created.len());
            }
        }
        target.check_integrity().unwrap();
    }
    assert_eq!(world.save_scene(&registry).unwrap(), before);
    assert!(refused > 0, "some of the damage must be caught");
    let _ = accepted;
    // The text itself is fine.
    world.load_scene_json(&text, &registry).unwrap();
    assert!(matches!(
        world.load_scene_json("", &registry),
        Err(SceneDataError::Read(_))
    ));
}

// A long mixed run.

#[derive(Debug, Default)]
struct Counter(u32);

#[derive(Clone, Debug)]
struct Spawned(u32);

#[derive(Clone, Debug)]
struct Hit(u32);

/// What a world looks like without its random persistent ids: objects by name.
fn shape(world: &World) -> BTreeMap<String, String> {
    let registry = fixture_registry();
    let data = world.save_scene(&registry).unwrap();
    let names: BTreeMap<_, _> = data
        .objects
        .iter()
        .map(|object| (object.uuid, object.name.clone()))
        .collect();
    data.objects
        .iter()
        .map(|object| {
            let parent = object.parent.map(|uuid| names[&uuid].clone());
            let components: Vec<String> = object
                .components
                .iter()
                .map(|component| format!("{}={:?}", component.type_path, component.value))
                .collect();
            (
                object.name.clone(),
                format!("{} {:?} {}", object.enabled, parent, components.join(";")),
            )
        })
        .collect()
}

fn soak_world(pool: Option<Arc<ThreadPool>>) -> World {
    let mut world = World::new();
    register_fixtures(&mut world);
    world.set_thread_pool(pool);
    world.insert_resource(Counter(0));
    for index in 0..(if cfg!(miri) { 10 } else { 30 }) {
        let entity = world
            .spawn_desc(ObjectDesc::new(format!("start {index}")))
            .unwrap();
        world
            .insert(
                entity,
                Health {
                    current: index,
                    max: 100,
                },
            )
            .unwrap();
        world
            .insert(
                entity,
                Transform::from_translation(Vec3::new(index as f32, 0.0, 0.0)),
            )
            .unwrap();
    }
    let schedule = world.schedule_mut();
    schedule.add_stage("act").unwrap();
    schedule.add_stage("react").unwrap();
    schedule.add_stage("settle").unwrap();
    schedule
        .add_system(
            "act",
            |mut counter: ResMut<Counter>,
             mut commands: SystemCommands,
             healths: Query<(Entity, &Health)>,
             mut out: EventWriter<Spawned>| {
                counter.0 += 1;
                let id = counter.0;
                let parent = healths
                    .iter()
                    .map(|(entity, _)| entity)
                    .nth(id as usize % 7);
                let mut spawn = commands.spawn_desc(ObjectDesc::new(format!("spawned {id}")));
                spawn.insert(Health {
                    current: id as i32,
                    max: 100,
                });
                spawn.insert(Transform::from_translation(Vec3::new(0.0, id as f32, 0.0)));
                if let Some(parent) = parent {
                    spawn.set_parent(parent);
                }
                out.send(Spawned(id));
            },
        )
        .unwrap();
    schedule
        .add_system("act", |mut healths: Query<&mut Health>| {
            for mut health in &mut healths {
                if health.current % 3 == 0 {
                    health.current += 1;
                }
            }
        })
        .unwrap();
    schedule
        .add_system(
            "react",
            |changed: Query<(Entity, &Health), Changed<Health>>,
             mut commands: SystemCommands,
             mut out: EventWriter<Hit>| {
                for (entity, health) in &changed {
                    if health.current > 40 {
                        commands.entity(entity).despawn();
                        out.send(Hit(health.current as u32));
                    } else if health.current % 5 == 0 {
                        commands.entity(entity).insert(Marker);
                    }
                }
            },
        )
        .unwrap();
    schedule
        .add_system(
            "react",
            |mut spawned: EventReader<Spawned>,
             mut hits: EventReader<Hit>,
             mut counter: ResMut<Counter>| {
                // Reading events is part of the mix; the counter keeps a sum of what was read.
                let read: u32 = spawned.read().map(|event| event.0).sum();
                let struck: u32 = hits.read().map(|event| event.0).sum();
                counter.0 += (read + struck) % 2;
            },
        )
        .unwrap();
    schedule.add_transform_propagation("settle").unwrap();
    world
}

#[test]
fn a_long_mixed_run_keeps_the_world_consistent_and_the_same_on_a_pool() {
    let frames = if cfg!(miri) { 2 } else { 80 };
    let mut reference = soak_world(None);
    let mut runs: Vec<World> = [1, 3]
        .into_iter()
        .map(|workers| soak_world(Some(Arc::new(pool(workers)))))
        .collect();
    for frame_number in 0..frames {
        reference.update(&frame()).unwrap();
        reference.check_integrity().unwrap();
        for world in &mut runs {
            world.update(&frame()).unwrap();
            world.check_integrity().unwrap();
            assert_eq!(shape(world), shape(&reference), "frame {frame_number}");
        }
    }
    assert!(
        reference.len() > if cfg!(miri) { 10 } else { 30 },
        "the run did something"
    );
    assert!(
        reference
            .last_schedule_report()
            .is_some_and(|report| report.is_ok())
    );
}

// Despawning many at once.

fn forest_data(seed: u64, count: usize) -> (World, Vec<Entity>) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut world = World::new();
    register_fixtures(&mut world);
    let mut entities: Vec<Entity> = Vec::new();
    for index in 0..count {
        let mut desc = ObjectDesc::new(format!("object {index}"));
        if !entities.is_empty() && rng.below(3) != 0 {
            desc = desc.with_parent(entities[rng.below(entities.len())].into());
        }
        let entity = world.spawn_desc(desc).unwrap();
        world.insert(entity, Marker).unwrap();
        entities.push(entity);
    }
    (world, entities)
}

#[test]
fn despawning_many_equals_despawning_one_by_one() {
    let registry = fixture_registry();
    for seed in 1..=(if cfg!(miri) { 2_u64 } else { 40 }) {
        let (original, entities) = forest_data(seed, if cfg!(miri) { 15 } else { 80 });
        let data = original.save_scene(&registry).unwrap();
        let mut rng = Rng(seed.wrapping_mul(7919) | 1);
        // Some entities, some twice, some under others that are listed too.
        let listed: Vec<Entity> = (0..rng.below(12) + 1)
            .map(|_| entities[rng.below(entities.len())])
            .collect();

        let mut many = World::new();
        register_fixtures(&mut many);
        let created = many.load_scene(&data, &registry).unwrap();
        let mut one_by_one = World::new();
        register_fixtures(&mut one_by_one);
        let created_again = one_by_one.load_scene(&data, &registry).unwrap();
        // The two copies have the same shape: the same positions in the data mean the same objects.
        let position = |entity: Entity| entities.iter().position(|&other| other == entity).unwrap();
        let in_many: Vec<Entity> = listed.iter().map(|&e| created[position(e)]).collect();
        let in_single: Vec<Entity> = listed.iter().map(|&e| created_again[position(e)]).collect();

        many.despawn_many(&in_many).unwrap();
        for entity in in_single {
            // One that went with an earlier one is gone already.
            let _ = one_by_one.despawn(entity);
        }
        assert!(
            many.save_scene(&registry).unwrap() == one_by_one.save_scene(&registry).unwrap(),
            "seed {seed}"
        );
        many.check_integrity().unwrap();
    }
}

#[test]
fn despawning_many_announces_each_object_once_after_its_descendants() {
    use object_system::events::ObjectDestroyed;
    use std::sync::Mutex;
    let mut world = World::new();
    let a = world.spawn();
    let a1 = world
        .spawn_desc(ObjectDesc::default().with_parent(a.into()))
        .unwrap();
    let b = world.spawn();
    let b1 = world
        .spawn_desc(ObjectDesc::default().with_parent(b.into()))
        .unwrap();
    let keep = world.spawn();
    let order = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&order);
    let bus = event::EventBus::new();
    let _subscription = bus.subscribe(move |event: &ObjectDestroyed| {
        sink.lock().unwrap().push(Entity::from(event.object));
    });
    world.set_event_bus(Some(bus));
    // `a1` is listed together with its parent and `b` twice.
    world.despawn_many(&[a, b, a1, b]).unwrap();
    assert_eq!(*order.lock().unwrap(), [a1, a, b1, b]);
    assert_eq!(world.len(), 1);
    assert!(world.hierarchy().contains(keep));
}

#[test]
fn despawning_many_with_a_dead_entity_changes_nothing() {
    let (mut world, entities) = forest_data(3, 20);
    let gone = world.spawn();
    world.despawn(gone).unwrap();
    let registry = fixture_registry();
    let before = world.save_scene(&registry).unwrap();
    let mut list = entities.clone();
    list.push(gone);
    assert!(world.despawn_many(&list).is_err());
    assert!(world.save_scene(&registry).unwrap() == before);
    world.check_integrity().unwrap();
    world.despawn_many(&[]).unwrap();
}

#[test]
fn a_command_despawns_many_and_a_hundred_thousand_siblings_are_fast_enough() {
    let count = if cfg!(miri) { 300 } else { 100_000 };
    let mut world = World::new();
    for _ in 0..count {
        world.spawn();
    }
    world.schedule_mut().add_stage("update").unwrap();
    world
        .schedule_mut()
        .add_system(
            "update",
            |q: Query<Entity>, mut commands: SystemCommands| {
                commands.despawn_many(q.iter());
            },
        )
        .unwrap();
    let started = std::time::Instant::now();
    world.update(&frame()).unwrap();
    assert!(world.is_empty());
    // One by one this takes about 1.7 s at this size; linear is a few tens of milliseconds. A generous bound.
    assert!(
        cfg!(miri) || started.elapsed() < std::time::Duration::from_millis(1_000),
        "{:?}",
        started.elapsed()
    );
}
