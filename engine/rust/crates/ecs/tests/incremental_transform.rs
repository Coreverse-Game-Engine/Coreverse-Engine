//! Incremental transform propagation: it does only what changed, and gives exactly what a full walk gives.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use ecs::{Changed, Entity, GlobalTransform, Query, Schedule, Tick, World};
use math::{Mat4, Vec3};
use object_system::{FrameContext, ObjectDesc, Scene, Transform};

fn frame() -> FrameContext {
    FrameContext::default().next(0.0)
}

fn at(x: f32, y: f32, z: f32) -> Transform {
    Transform::from_translation(Vec3::new(x, y, z))
}

fn spawn(world: &mut World, parent: Option<Entity>, transform: Option<Transform>) -> Entity {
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

/// The entities whose `GlobalTransform` was written (added or changed) after `since`.
fn rewritten(world: &World, since: Tick) -> HashSet<Entity> {
    world
        .query_filtered_since::<Entity, Changed<GlobalTransform>>(since)
        .collect()
}

fn translation(world: &World, entity: Entity) -> Vec3 {
    world.get::<GlobalTransform>(entity).unwrap().translation()
}

/// root ── a ── a1, a2
///      └─ b ── b1
/// other ── o1
fn forest() -> (World, [Entity; 8]) {
    let mut world = World::new();
    let root = spawn(&mut world, None, Some(at(1.0, 0.0, 0.0)));
    let a = spawn(&mut world, Some(root), Some(at(0.0, 1.0, 0.0)));
    let a1 = spawn(&mut world, Some(a), Some(at(0.0, 0.0, 1.0)));
    let a2 = spawn(&mut world, Some(a), Some(at(0.0, 0.0, 2.0)));
    let b = spawn(&mut world, Some(root), Some(at(0.0, 2.0, 0.0)));
    let b1 = spawn(&mut world, Some(b), Some(at(0.0, 0.0, 3.0)));
    let other = spawn(&mut world, None, Some(at(10.0, 0.0, 0.0)));
    let o1 = spawn(&mut world, Some(other), Some(at(0.0, 5.0, 0.0)));
    (world, [root, a, a1, a2, b, b1, other, o1])
}

#[test]
fn the_first_call_does_everything_and_the_second_nothing() {
    let (mut world, all) = forest();
    let start = world.checkpoint();
    world.propagate_transforms().unwrap();
    assert_eq!(rewritten(&world, start), all.into_iter().collect());
    let mark = world.checkpoint();
    world.propagate_transforms().unwrap();
    assert!(rewritten(&world, mark).is_empty());
    assert_eq!(translation(&world, all[2]), Vec3::new(1.0, 1.0, 1.0));
}

#[test]
fn moving_one_object_rewrites_only_its_subtree() {
    let (mut world, [root, a, a1, a2, b, b1, other, o1]) = forest();
    world.propagate_transforms().unwrap();
    let mark = world.checkpoint();
    world.get_mut::<Transform>(a).unwrap().translation = Vec3::new(0.0, 7.0, 0.0);
    world.propagate_transforms().unwrap();
    assert_eq!(rewritten(&world, mark), HashSet::from([a, a1, a2]));
    assert_eq!(translation(&world, a2), Vec3::new(1.0, 7.0, 2.0));
    for untouched in [root, b, b1, other, o1] {
        assert!(!rewritten(&world, mark).contains(&untouched));
    }
}

#[test]
fn a_change_that_leaves_the_matrix_alone_stops_there() {
    let (mut world, [_, a, ..]) = forest();
    world.propagate_transforms().unwrap();
    let mark = world.checkpoint();
    // Written, with the same value.
    let same = *world.get::<Transform>(a).unwrap();
    *world.get_mut::<Transform>(a).unwrap() = same;
    world.propagate_transforms().unwrap();
    assert!(rewritten(&world, mark).is_empty());
}

#[test]
fn a_new_object_a_new_parent_and_a_new_transform_are_picked_up() {
    let (mut world, [root, a, a1, _, b, b1, ..]) = forest();
    world.propagate_transforms().unwrap();

    // A new child.
    let mark = world.checkpoint();
    let child = spawn(&mut world, Some(b1), Some(at(0.0, 0.0, 0.5)));
    world.propagate_transforms().unwrap();
    assert_eq!(rewritten(&world, mark), HashSet::from([child]));
    assert_eq!(translation(&world, child), Vec3::new(1.0, 2.0, 3.5));

    // Another parent: the whole subtree moves.
    let mark = world.checkpoint();
    world.set_parent(a.into(), Some(b.into())).unwrap();
    world.propagate_transforms().unwrap();
    let expected: HashSet<Entity> = [a, a1, world.hierarchy().children(a)[1]].into();
    assert_eq!(rewritten(&world, mark), expected);
    assert_eq!(translation(&world, a1), Vec3::new(1.0, 2.0 + 1.0, 1.0));

    // An object that had no Transform gets one.
    let plain = spawn(&mut world, Some(root), None);
    world.propagate_transforms().unwrap();
    assert!(!world.has::<GlobalTransform>(plain).unwrap());
    let mark = world.checkpoint();
    world.insert(plain, at(0.0, 0.0, 9.0)).unwrap();
    world.propagate_transforms().unwrap();
    assert_eq!(rewritten(&world, mark), HashSet::from([plain]));
    assert_eq!(translation(&world, plain), Vec3::new(1.0, 0.0, 9.0));
}

#[test]
fn removing_a_transform_passes_the_parents_matrix_on_to_what_is_below() {
    let (mut world, [root, a, a1, ..]) = forest();
    world.propagate_transforms().unwrap();
    let mark = world.checkpoint();
    world.remove::<Transform>(a).unwrap();
    world.propagate_transforms().unwrap();
    assert!(!world.has::<GlobalTransform>(a).unwrap());
    // `a1` hangs under an object without a Transform now: root * a1.
    assert_eq!(translation(&world, a1), Vec3::new(1.0, 0.0, 1.0));
    assert!(rewritten(&world, mark).contains(&a1));
    let _ = root;
    world.check_integrity().unwrap();
}

#[test]
fn an_object_without_a_transform_in_the_middle_passes_changes_through() {
    let mut world = World::new();
    let root = spawn(&mut world, None, Some(at(1.0, 0.0, 0.0)));
    let middle = spawn(&mut world, Some(root), None);
    let leaf = spawn(&mut world, Some(middle), Some(at(0.0, 1.0, 0.0)));
    world.propagate_transforms().unwrap();
    let mark = world.checkpoint();
    world.get_mut::<Transform>(root).unwrap().translation.x = 4.0;
    world.propagate_transforms().unwrap();
    assert_eq!(rewritten(&world, mark), HashSet::from([root, leaf]));
    assert_eq!(translation(&world, leaf), Vec3::new(4.0, 1.0, 0.0));
}

#[test]
fn a_change_that_bypasses_detection_needs_the_full_walk() {
    let mut world = World::new();
    let entity = spawn(&mut world, None, Some(at(1.0, 0.0, 0.0)));
    world.propagate_transforms().unwrap();
    world
        .entity_query_mut::<&mut Transform>(entity)
        .unwrap()
        .unwrap()
        .bypass_change_detection()
        .translation
        .x = 5.0;
    world.propagate_transforms().unwrap();
    assert_eq!(
        translation(&world, entity).x,
        1.0,
        "not noticed, as documented"
    );
    world.propagate_transforms_full().unwrap();
    assert_eq!(translation(&world, entity).x, 5.0);
}

#[test]
fn a_scene_that_was_loaded_is_propagated_from_scratch() {
    use object_system::conformance::{fixture_registry, register_fixtures};
    let (original, all) = forest();
    let registry = fixture_registry();
    let data = original.save_scene(&registry).unwrap();
    let mut world = World::new();
    register_fixtures(&mut world);
    world.propagate_transforms().unwrap();
    world.load_scene(&data, &registry).unwrap();
    world.propagate_transforms().unwrap();
    assert_eq!(world.query::<&GlobalTransform>().count(), all.len());
    for entity in world.entities() {
        assert_eq!(
            world.get::<GlobalTransform>(entity).unwrap().matrix,
            world.compute_global_transform(entity).unwrap().matrix
        );
    }
}

// In a schedule.

#[test]
fn a_system_sees_only_the_worlds_that_moved() {
    let (mut world, [_, a, a1, a2, ..]) = forest();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    schedule
        .add_system(
            "update",
            move |mut transforms: Query<(Entity, &mut Transform)>| {
                for (entity, mut transform) in &mut transforms {
                    if entity == a {
                        transform.translation.y += 1.0;
                    }
                }
            },
        )
        .unwrap();
    schedule.add_transform_propagation("update").unwrap();
    schedule
        .add_system(
            "update",
            move |moved: Query<Entity, Changed<GlobalTransform>>| {
                let mut entities: Vec<Entity> = moved.iter().collect();
                entities.sort_by_key(|entity| entity.index());
                sink.lock().unwrap().push(entities);
            },
        )
        .unwrap();
    for _ in 0..3 {
        assert!(schedule.run(&mut world, &frame(), None).is_ok());
    }
    let seen = seen.lock().unwrap();
    // The first frame: everything is new. After that only `a` and what hangs under it.
    assert_eq!(seen[0].len(), 8);
    assert_eq!(seen[1], [a, a1, a2]);
    assert_eq!(seen[2], [a, a1, a2]);
}

// Many shapes of change: the result must be the recursive definition, exactly, after every step.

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

    fn unit(&mut self) -> f32 {
        self.below(2000) as f32 / 100.0 - 10.0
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

fn random_transform(rng: &mut Rng) -> Transform {
    Transform::new(
        Vec3::new(rng.unit(), rng.unit(), rng.unit()),
        math::Quat::IDENTITY,
        Vec3::splat(1.0 + rng.below(3) as f32),
    )
}

fn assert_matches_the_definition(world: &World, seed: u64, step: usize) {
    for entity in world.entities() {
        let has_transform = world.has::<Transform>(entity).unwrap();
        match world.get::<GlobalTransform>(entity) {
            Ok(global) => {
                assert!(
                    has_transform,
                    "seed {seed}, step {step}: a matrix without a transform"
                );
                assert!(
                    global.matrix == recursive_global(world, entity),
                    "seed {seed}, step {step}: wrong matrix"
                );
            }
            Err(_) => assert!(
                !has_transform,
                "seed {seed}, step {step}: a transform without a matrix"
            ),
        }
    }
}

#[test]
fn incremental_propagation_equals_the_definition_after_random_changes() {
    let seeds: u64 = if cfg!(miri) { 2 } else { 30 };
    let steps = if cfg!(miri) { 10 } else { 60 };
    for seed in 1..=seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut world = World::new();
        let mut alive: Vec<Entity> = Vec::new();
        // Small worlds (where many changes mean the full walk takes over) and larger ones (where they stay
        // incremental).
        let initial = if cfg!(miri) {
            8
        } else {
            20 + (seed as usize % 3) * 60
        };
        for _ in 0..initial {
            let parent =
                (!alive.is_empty() && rng.below(4) != 0).then(|| alive[rng.below(alive.len())]);
            let transform = (rng.below(5) != 0).then(|| random_transform(&mut rng));
            alive.push(spawn(&mut world, parent, transform));
        }
        world.propagate_transforms().unwrap();
        assert_matches_the_definition(&world, seed, 0);
        for step in 1..=steps {
            for _ in 0..=rng.below(3) {
                if alive.is_empty() {
                    break;
                }
                let entity = alive[rng.below(alive.len())];
                match rng.below(9) {
                    0 | 1 => {
                        if let Ok(transform) = world.get_mut::<Transform>(entity) {
                            *transform = random_transform(&mut rng);
                        }
                    }
                    2 => {
                        if let Some(mut transform) =
                            world.entity_query_mut::<&mut Transform>(entity).unwrap()
                        {
                            transform.translation.x += 1.0;
                        }
                    }
                    3 => {
                        let parent = alive[rng.below(alive.len())];
                        let _ = world.set_parent(entity.into(), Some(parent.into()));
                    }
                    4 => world.set_parent(entity.into(), None).unwrap(),
                    5 => {
                        let parent = (rng.below(3) != 0).then(|| alive[rng.below(alive.len())]);
                        let transform = (rng.below(4) != 0).then(|| random_transform(&mut rng));
                        alive.push(spawn(&mut world, parent, transform));
                    }
                    6 => {
                        if world.has::<Transform>(entity).unwrap() {
                            world.remove::<Transform>(entity).unwrap();
                        } else {
                            world.insert(entity, random_transform(&mut rng)).unwrap();
                        }
                    }
                    7 => {
                        // Despawns the subtree too.
                        let gone: HashSet<Entity> = std::iter::once(entity)
                            .chain(world.hierarchy().descendants(entity))
                            .collect();
                        world.despawn(entity).unwrap();
                        alive.retain(|other| !gone.contains(other));
                    }
                    _ => world.set_enabled(entity.into(), rng.below(2) == 0).unwrap(),
                }
            }
            if rng.below(4) != 0 {
                world.propagate_transforms().unwrap();
                assert_matches_the_definition(&world, seed, step);
            }
        }
        world.propagate_transforms().unwrap();
        assert_matches_the_definition(&world, seed, usize::MAX);
        world.check_integrity().unwrap();
        // The full walk finds nothing left to correct.
        let mark = world.checkpoint();
        world.propagate_transforms_full().unwrap();
        assert!(rewritten(&world, mark).is_empty(), "seed {seed}");
    }
}

#[test]
fn moving_most_of_the_world_gives_what_moving_a_little_gives() {
    // More than a third changed: the walk over everything takes over, with the same result.
    let (mut world, all) = forest();
    world.propagate_transforms().unwrap();
    let mark = world.checkpoint();
    for &entity in &all[..6] {
        world.get_mut::<Transform>(entity).unwrap().translation.z += 1.0;
    }
    world.propagate_transforms().unwrap();
    let moved: HashSet<Entity> = rewritten(&world, mark);
    assert_eq!(moved, all[..6].iter().copied().collect());
    for entity in world.entities() {
        assert!(
            world.get::<GlobalTransform>(entity).unwrap().matrix
                == world.compute_global_transform(entity).unwrap().matrix
        );
    }
}
