//! World matrices: `GlobalTransform`, transform propagation, keeping the world place when reparenting, and the
//! exclusive systems that run propagation inside a schedule.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ecs::{Entity, GlobalTransform, Query, ResMut, Schedule, SystemCommands, World};
use event::EventBus;
use math::{Degrees, Mat4, Quat, Vec3};
use object_system::conformance::fixture_registry;
use object_system::data::capture;
use object_system::events::ComponentAdded;
use object_system::{FrameContext, ObjectDesc, Scene, SceneError, Transform};
use reflection::{Reflect, Typed};
use threading::{PoolConfig, ThreadPool, WorkerCount};

const EPS: f32 = 1e-4;

fn near(a: Vec3, b: Vec3) -> bool {
    (a.x - b.x).abs() < EPS && (a.y - b.y).abs() < EPS && (a.z - b.z).abs() < EPS
}

fn frame() -> FrameContext {
    FrameContext::default().next(0.0)
}

fn pool(workers: usize) -> ThreadPool {
    ThreadPool::new(PoolConfig::new().with_workers(WorkerCount::Exact(workers))).unwrap()
}

fn spawn_at(world: &mut World, parent: Option<Entity>, transform: Option<Transform>) -> Entity {
    let mut desc = ObjectDesc::default();
    if let Some(parent) = parent {
        desc = desc.with_parent(parent.into());
    }
    let entity = world.spawn_desc(desc).unwrap();
    if let Some(transform) = transform {
        world.insert(entity, transform).unwrap();
    }
    entity
}

fn at(x: f32, y: f32, z: f32) -> Transform {
    Transform::from_translation(Vec3::new(x, y, z))
}

fn global(world: &World, entity: Entity) -> GlobalTransform {
    *world.get::<GlobalTransform>(entity).unwrap()
}

#[test]
fn translations_add_up_down_the_chain() {
    let mut world = World::new();
    let root = spawn_at(&mut world, None, Some(at(1.0, 0.0, 0.0)));
    let child = spawn_at(&mut world, Some(root), Some(at(0.0, 2.0, 0.0)));
    let leaf = spawn_at(&mut world, Some(child), Some(at(0.0, 0.0, 3.0)));
    world.propagate_transforms().unwrap();
    assert!(near(
        global(&world, root).translation(),
        Vec3::new(1.0, 0.0, 0.0)
    ));
    assert!(near(
        global(&world, child).translation(),
        Vec3::new(1.0, 2.0, 0.0)
    ));
    assert!(near(
        global(&world, leaf).translation(),
        Vec3::new(1.0, 2.0, 3.0)
    ));
}

#[test]
fn a_parent_rotates_and_scales_its_children() {
    let mut world = World::new();
    let turn = Quat::from_axis_angle(Vec3::Y, Degrees(90.0_f32));
    let parent = Transform::new(Vec3::new(10.0, 0.0, 0.0), turn, Vec3::splat(2.0));
    let root = spawn_at(&mut world, None, Some(parent));
    let child = spawn_at(&mut world, Some(root), Some(at(1.0, 0.0, 0.0)));
    world.propagate_transforms().unwrap();
    let expected = parent.transform_point(Vec3::new(1.0, 0.0, 0.0));
    assert!(near(global(&world, child).translation(), expected));
    assert!(near(
        global(&world, child).transform_point(Vec3::new(0.0, 1.0, 0.0)),
        parent.transform_point(Vec3::new(1.0, 1.0, 0.0)),
    ));
    // 2x scale and a quarter turn about y: the local x axis ends up along world -z, twice as long.
    assert!(near(expected, Vec3::new(10.0, 0.0, -2.0)));
}

#[test]
fn an_uneven_scale_above_a_rotation_keeps_its_shear_in_the_matrix() {
    let mut world = World::new();
    let stretch = Transform::from_scale(Vec3::new(3.0, 1.0, 1.0));
    let turn = Transform::from_rotation(Quat::from_axis_angle(Vec3::Z, Degrees(45.0_f32)));
    let root = spawn_at(&mut world, None, Some(stretch));
    let child = spawn_at(&mut world, Some(root), Some(turn));
    world.propagate_transforms().unwrap();
    let expected = stretch.to_matrix() * turn.to_matrix();
    assert_eq!(global(&world, child).matrix, expected);
    // A shear cannot be a `Transform`: taking it apart does not give the same matrix back.
    let taken_apart = global(&world, child).to_transform().unwrap();
    assert_ne!(taken_apart.to_matrix(), expected);
    assert_eq!(global(&world, root).to_transform().unwrap(), stretch);
}

#[test]
fn an_object_without_a_transform_passes_its_parents_matrix_on() {
    let mut world = World::new();
    let root = spawn_at(&mut world, None, Some(at(1.0, 0.0, 0.0)));
    let middle = spawn_at(&mut world, Some(root), None);
    let leaf = spawn_at(&mut world, Some(middle), Some(at(0.0, 1.0, 0.0)));
    world.propagate_transforms().unwrap();
    assert!(near(
        global(&world, leaf).translation(),
        Vec3::new(1.0, 1.0, 0.0)
    ));
    assert!(!world.has::<GlobalTransform>(middle).unwrap());
    assert_eq!(
        world.compute_global_transform(middle).unwrap(),
        global(&world, root)
    );
}

#[test]
fn propagation_follows_changes_and_is_idempotent() {
    let mut world = World::new();
    let root = spawn_at(&mut world, None, Some(at(1.0, 0.0, 0.0)));
    let child = spawn_at(&mut world, Some(root), Some(at(0.0, 1.0, 0.0)));
    world.propagate_transforms().unwrap();
    let first = global(&world, child);
    world.propagate_transforms().unwrap();
    assert_eq!(global(&world, child), first);

    world.get_mut::<Transform>(root).unwrap().translation = Vec3::new(5.0, 0.0, 0.0);
    // Stale until the next propagation.
    assert_eq!(global(&world, child), first);
    world.propagate_transforms().unwrap();
    assert!(near(
        global(&world, child).translation(),
        Vec3::new(5.0, 1.0, 0.0)
    ));

    world.set_parent(child.into(), None).unwrap();
    world.propagate_transforms().unwrap();
    assert!(near(
        global(&world, child).translation(),
        Vec3::new(0.0, 1.0, 0.0)
    ));

    world.despawn(root).unwrap();
    world.propagate_transforms().unwrap();
    world.check_integrity().unwrap();
}

#[test]
fn an_object_that_loses_its_transform_loses_its_global_one() {
    let mut world = World::new();
    let entity = spawn_at(&mut world, None, Some(at(1.0, 2.0, 3.0)));
    world.propagate_transforms().unwrap();
    assert!(world.has::<GlobalTransform>(entity).unwrap());
    world.remove::<Transform>(entity).unwrap();
    world.propagate_transforms().unwrap();
    assert!(!world.has::<GlobalTransform>(entity).unwrap());
    world.check_integrity().unwrap();
}

#[test]
fn disabled_objects_are_propagated_too() {
    let mut world = World::new();
    let root = spawn_at(&mut world, None, Some(at(1.0, 0.0, 0.0)));
    let child = spawn_at(&mut world, Some(root), Some(at(0.0, 1.0, 0.0)));
    world.set_enabled(root.into(), false).unwrap();
    world.propagate_transforms().unwrap();
    assert!(near(
        global(&world, child).translation(),
        Vec3::new(1.0, 1.0, 0.0)
    ));
}

#[test]
fn queries_see_the_global_transform_like_any_component() {
    let mut world = World::new();
    let root = spawn_at(&mut world, None, Some(at(1.0, 0.0, 0.0)));
    let child = spawn_at(&mut world, Some(root), Some(at(0.0, 1.0, 0.0)));
    world.propagate_transforms().unwrap();
    let mut found: Vec<(Entity, Vec3)> = world
        .query::<(Entity, &Transform, &GlobalTransform)>()
        .map(|(entity, _, global)| (entity, global.translation()))
        .collect();
    found.sort_by_key(|(entity, _)| entity.index());
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].0, root);
    assert!(near(found[1].1, Vec3::new(1.0, 1.0, 0.0)) && found[1].0 == child);
}

#[test]
fn the_global_transform_is_invisible_to_the_object_model() {
    let mut world = World::new();
    let entity = spawn_at(&mut world, None, Some(at(1.0, 2.0, 3.0)));
    let registry = fixture_registry();
    let before = capture(&world, &registry).unwrap();

    let announced = Arc::new(AtomicUsize::new(0));
    let bus = EventBus::new();
    let counter = Arc::clone(&announced);
    let _subscription = bus.subscribe(move |_: &ComponentAdded| {
        counter.fetch_add(1, Ordering::Relaxed);
    });
    world.set_event_bus(Some(bus));

    world.propagate_transforms().unwrap();
    assert!(world.has::<GlobalTransform>(entity).unwrap());
    let key = GlobalTransform::static_type_info().key();
    let id = entity.into();
    // Not listed, not reachable by key, not saved, no event.
    assert_eq!(world.component_types(id).unwrap().len(), 1);
    assert!(!world.component_types(id).unwrap().contains(&key));
    assert!(!world.has_component(id, key).unwrap());
    assert!(world.component(id, key).is_err());
    assert!(capture(&world, &registry).unwrap() == before);
    assert_eq!(announced.load(Ordering::Relaxed), 0);
    // A scene cannot add or remove it either.
    assert!(matches!(
        world.add_component(id, Box::new(GlobalTransform::IDENTITY)),
        Err(SceneError::ComponentNotRegistered { .. })
    ));
    assert!(world.remove_component(id, key).is_err());
    assert!(world.has::<GlobalTransform>(entity).unwrap());
    // Components that are not transient still announce.
    world.insert(entity, Marker).unwrap();
    assert_eq!(announced.load(Ordering::Relaxed), 1);
}

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_transform_tests::Marker")]
struct Marker;

#[test]
fn keeping_the_world_transform_when_reparenting() {
    let mut world = World::new();
    let turn = Quat::from_axis_angle(Vec3::Y, Degrees(90.0_f32));
    let a = spawn_at(
        &mut world,
        None,
        Some(Transform::new(
            Vec3::new(5.0, 0.0, 0.0),
            turn,
            Vec3::splat(2.0),
        )),
    );
    let b = spawn_at(&mut world, None, Some(at(0.0, 3.0, 0.0)));
    let child = spawn_at(&mut world, Some(a), Some(at(1.0, 1.0, 1.0)));
    let before = world.compute_global_transform(child).unwrap();

    world
        .set_parent_keeping_world_transform(child, Some(b))
        .unwrap();
    assert_eq!(world.hierarchy().parent(child), Some(b));
    let after = world.compute_global_transform(child).unwrap();
    assert!(near(before.translation(), after.translation()));
    assert!(near(
        before.transform_point(Vec3::new(1.0, 2.0, 3.0)),
        after.transform_point(Vec3::new(1.0, 2.0, 3.0)),
    ));

    // To a root: the local transform becomes the world one.
    world
        .set_parent_keeping_world_transform(child, None)
        .unwrap();
    let local = *world.get::<Transform>(child).unwrap();
    assert!(near(local.translation, after.translation()));
    assert!(near(local.scale, Vec3::splat(2.0)));
}

#[test]
fn keeping_the_world_transform_fails_without_changing_anything() {
    let mut world = World::new();
    let flat = spawn_at(
        &mut world,
        None,
        Some(Transform::from_scale(Vec3::new(1.0, 0.0, 1.0))),
    );
    let parent = spawn_at(&mut world, None, Some(at(1.0, 0.0, 0.0)));
    let child = spawn_at(&mut world, Some(parent), Some(at(0.0, 1.0, 0.0)));
    let grandchild = spawn_at(&mut world, Some(child), Some(at(0.0, 0.0, 1.0)));

    // The new parent cannot be undone.
    let before = *world.get::<Transform>(child).unwrap();
    assert!(matches!(
        world.set_parent_keeping_world_transform(child, Some(flat)),
        Err(SceneError::Unsupported { .. })
    ));
    assert_eq!(world.hierarchy().parent(child), Some(parent));
    assert_eq!(*world.get::<Transform>(child).unwrap(), before);

    // A cycle.
    assert!(matches!(
        world.set_parent_keeping_world_transform(child, Some(grandchild)),
        Err(SceneError::HierarchyCycle { .. })
    ));
    assert_eq!(world.hierarchy().parent(child), Some(parent));
    assert_eq!(*world.get::<Transform>(child).unwrap(), before);
    world.check_integrity().unwrap();
}

#[test]
fn an_object_without_a_transform_is_just_reparented() {
    let mut world = World::new();
    let a = spawn_at(&mut world, None, Some(at(1.0, 0.0, 0.0)));
    let plain = spawn_at(&mut world, None, None);
    world
        .set_parent_keeping_world_transform(plain, Some(a))
        .unwrap();
    assert_eq!(world.hierarchy().parent(plain), Some(a));
    assert!(!world.has::<Transform>(plain).unwrap());
}

#[test]
fn the_command_keeps_the_world_transform_too() {
    let mut world = World::new();
    let a = spawn_at(&mut world, None, Some(at(10.0, 0.0, 0.0)));
    let child = spawn_at(&mut world, None, Some(at(11.0, 0.0, 0.0)));
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    schedule
        .add_system("update", move |mut commands: SystemCommands| {
            commands.entity(child).set_parent_keeping_world_transform(a);
        })
        .unwrap();
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert_eq!(world.hierarchy().parent(child), Some(a));
    assert!(near(
        world.get::<Transform>(child).unwrap().translation,
        Vec3::new(1.0, 0.0, 0.0)
    ));
}

// Exclusive systems and propagation inside a schedule.

#[derive(Debug, Default)]
struct Log(Vec<String>);

fn mover(mut transforms: Query<&mut Transform>) {
    for mut transform in &mut transforms {
        transform.translation.x += 1.0;
    }
}

#[test]
fn an_exclusive_system_is_a_barrier_inside_its_stage() {
    let mut world = World::new();
    world.insert_resource(Log::default());
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    schedule
        .add_named_system("update", "before_a", |mut log: ResMut<Log>| {
            log.0.push("before_a".into())
        })
        .unwrap();
    schedule
        .add_named_system("update", "before_b", |_: Query<&Transform>| {})
        .unwrap();
    schedule
        .add_exclusive_system("update", "barrier", |world: &mut World| {
            world
                .resource_mut::<Log>()
                .unwrap()
                .0
                .push("barrier".into());
        })
        .unwrap();
    schedule
        .add_named_system("update", "after", |mut log: ResMut<Log>| {
            log.0.push("after".into())
        })
        .unwrap();
    assert_eq!(
        schedule.waves("update").unwrap(),
        vec![vec!["before_a", "before_b"], vec!["barrier"], vec!["after"]]
    );
    for pool in [None, Some(pool(3))] {
        world.resource_mut::<Log>().unwrap().0.clear();
        assert!(schedule.run(&mut world, &frame(), pool.as_ref()).is_ok());
        assert_eq!(
            world.resource::<Log>().unwrap().0,
            ["before_a", "barrier", "after"]
        );
    }
}

#[test]
fn exclusive_systems_are_described_by_the_schedule() {
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    schedule
        .add_exclusive_system("update", "x", |_: &mut World| {})
        .unwrap();
    schedule.add_transform_propagation("update").unwrap();
    assert_eq!(schedule.system_count(), 2);
    assert!(ecs::System::exclusive("e", |_: &mut World| {}).is_exclusive());
    assert!(matches!(
        schedule.add_exclusive_system("nope", "x", |_: &mut World| {}),
        Err(ecs::ScheduleError::UnknownStage(_))
    ));
}

#[test]
fn propagation_in_a_schedule_makes_later_systems_see_this_frames_movement() {
    let mut world = World::new();
    let root = spawn_at(&mut world, None, Some(at(0.0, 0.0, 0.0)));
    let child = spawn_at(&mut world, Some(root), Some(at(0.0, 5.0, 0.0)));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    schedule.add_system("update", mover).unwrap();
    schedule.add_transform_propagation("update").unwrap();
    schedule
        .add_system(
            "update",
            move |globals: Query<(Entity, &GlobalTransform)>| {
                for (entity, global) in &globals {
                    if entity == child {
                        sink.lock().unwrap().push(global.translation().x);
                    }
                }
            },
        )
        .unwrap();
    for _ in 0..3 {
        assert!(schedule.run(&mut world, &frame(), None).is_ok());
    }
    // Both the root and the child move by one each frame, so the child is two ahead of the frame count.
    assert_eq!(*seen.lock().unwrap(), [2.0, 4.0, 6.0]);
}

// Many shapes of forest: the result must be the recursive definition, exactly.

struct Lcg(u64);

impl Lcg {
    fn next(&mut self, below: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % below
    }

    fn unit(&mut self) -> f32 {
        self.next(2000) as f32 / 1000.0 - 1.0
    }
}

fn recursive_global(world: &World, entity: Entity) -> Mat4 {
    let parent = world
        .hierarchy()
        .parent(entity)
        .map_or(Mat4::IDENTITY, |parent| recursive_global(world, parent));
    match world.get::<Transform>(entity) {
        Ok(local) => parent * local.to_matrix(),
        Err(_) => parent,
    }
}

/// A random forest as data: for each object its parent (an index of an earlier object) and its transform, then a
/// few reparentings. Made once, so that two worlds built from it hold the very same numbers (the `sin` and `cos` of
/// `Quat::from_axis_angle` are not repeatable to the last bit under Miri, which perturbs them on purpose).
struct Plan {
    objects: Vec<(Option<usize>, Option<Transform>)>,
    moves: Vec<(usize, usize)>,
}

fn random_plan(seed: u64) -> Plan {
    let mut random = Lcg(seed);
    let count = if cfg!(miri) { 20 } else { 80 };
    let mut objects = Vec::new();
    for index in 0..count {
        let parent = (index > 0 && random.next(5) != 0).then(|| random.next(index));
        let transform = (random.next(6) != 0).then(|| {
            Transform::new(
                Vec3::new(random.unit(), random.unit(), random.unit()),
                Quat::from_axis_angle(Vec3::Y, Degrees(random.unit() * 90.0)),
                Vec3::splat(1.0 + random.unit().abs()),
            )
        });
        objects.push((parent, transform));
    }
    let moves = (0..20)
        .map(|_| (random.next(count), random.next(count)))
        .collect();
    Plan { objects, moves }
}

fn build_world(plan: &Plan) -> World {
    let mut world = World::new();
    let mut entities: Vec<Entity> = Vec::new();
    for &(parent, transform) in &plan.objects {
        let parent = parent.map(|index| entities[index]);
        entities.push(spawn_at(&mut world, parent, transform));
    }
    for &(entity, parent) in &plan.moves {
        let _ = world.set_parent(entities[entity].into(), Some(entities[parent].into()));
    }
    world
}

fn random_world(seed: u64) -> World {
    build_world(&random_plan(seed))
}

#[test]
fn propagation_equals_the_recursive_definition_on_random_forests() {
    for seed in 0..(if cfg!(miri) { 2 } else { 25 }) {
        let mut world = random_world(seed);
        world.propagate_transforms().unwrap();
        for entity in world.entities() {
            let expected = recursive_global(&world, entity);
            match world.get::<GlobalTransform>(entity) {
                Ok(global) => assert!(global.matrix == expected, "seed {seed}"),
                Err(_) => assert!(!world.has::<Transform>(entity).unwrap(), "seed {seed}"),
            }
            if world.has::<Transform>(entity).unwrap() {
                assert!(world.has::<GlobalTransform>(entity).unwrap(), "seed {seed}");
            }
        }
        world.check_integrity().unwrap();
    }
}

#[test]
fn propagation_in_a_schedule_with_a_pool_gives_the_same_matrices() {
    let plan = random_plan(7);
    let run = |pool: Option<&ThreadPool>| {
        let mut world = build_world(&plan);
        let mut schedule = Schedule::new();
        schedule.add_stage("update").unwrap();
        schedule.add_system("update", mover).unwrap();
        schedule.add_transform_propagation("update").unwrap();
        for _ in 0..3 {
            assert!(schedule.run(&mut world, &frame(), pool).is_ok());
        }
        world
            .query::<(Entity, &GlobalTransform)>()
            .map(|(entity, global)| (entity, global.matrix))
            .collect::<Vec<_>>()
    };
    let mut reference = run(None);
    reference.sort_by_key(|(entity, _)| entity.index());
    let pool = pool(4);
    let mut parallel = run(Some(&pool));
    parallel.sort_by_key(|(entity, _)| entity.index());
    assert!(parallel == reference);
}
