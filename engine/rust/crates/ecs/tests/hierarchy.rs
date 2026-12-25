//! The hierarchy as systems and plain code read it: `HierarchyView` and the `Hierarchy` parameter.

use ecs::{Entity, Hierarchy, Query, ResMut, Schedule, SystemCommands, World};
use object_system::{FrameContext, ObjectDesc, Scene};
use reflection::Reflect;
use threading::{PoolConfig, ThreadPool, WorkerCount};

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_hierarchy_tests::Depth")]
struct Depth(usize);

#[derive(Debug, Default)]
struct Order(Vec<Entity>);

fn frame() -> FrameContext {
    FrameContext::default().next(0.0)
}

/// root ── a ── c ── d
///      └─ b
fn sample() -> (World, [Entity; 5]) {
    let mut world = World::new();
    let root = world.spawn();
    let child = |world: &mut World, parent| {
        world
            .spawn_desc(ObjectDesc::default().with_parent(Entity::into(parent)))
            .unwrap()
    };
    let a = child(&mut world, root);
    let b = child(&mut world, root);
    let c = child(&mut world, a);
    let d = child(&mut world, c);
    (world, [root, a, b, c, d])
}

#[test]
fn the_view_reads_parents_and_children() {
    let (world, [root, a, b, c, d]) = sample();
    let view = world.hierarchy();
    assert_eq!(view.roots(), [root]);
    assert_eq!(view.parent(root), None);
    assert_eq!(view.parent(c), Some(a));
    assert_eq!(view.children(root), [a, b]);
    assert_eq!(view.children(d), []);
    assert!(view.contains(d));
    assert_eq!(view.depth(root), Some(0));
    assert_eq!(view.depth(d), Some(3));
    assert_eq!(view.root_of(d), Some(root));
    assert_eq!(view.root_of(root), Some(root));
    assert!(view.is_ancestor_of(a, d));
    assert!(!view.is_ancestor_of(d, a));
    assert!(!view.is_ancestor_of(a, a));
    assert!(!view.is_ancestor_of(b, d));
}

#[test]
fn ancestors_go_up_and_descendants_go_down_in_order() {
    let (world, [root, a, b, c, d]) = sample();
    let view = world.hierarchy();
    assert_eq!(view.ancestors(d).collect::<Vec<_>>(), [c, a, root]);
    assert_eq!(view.ancestors(root).count(), 0);
    // Parents before their children, siblings in the order they were added.
    assert_eq!(view.descendants(root).collect::<Vec<_>>(), [a, c, d, b]);
    assert_eq!(view.descendants(a).collect::<Vec<_>>(), [c, d]);
    assert_eq!(view.descendants(d).count(), 0);
}

#[test]
fn an_entity_that_is_gone_has_nothing() {
    let (mut world, [_, a, _, c, d]) = sample();
    world.despawn(a).unwrap();
    let view = world.hierarchy();
    for gone in [a, c, d] {
        assert!(!view.contains(gone));
        assert_eq!(view.parent(gone), None);
        assert_eq!(view.children(gone), []);
        assert_eq!(view.depth(gone), None);
        assert_eq!(view.root_of(gone), None);
        assert!(!view.is_enabled(gone));
        assert!(!view.is_active(gone));
        assert_eq!(view.descendants(gone).count(), 0);
    }
}

#[test]
fn active_means_the_entity_and_all_its_ancestors_are_enabled() {
    let (mut world, [root, a, b, c, d]) = sample();
    world.set_enabled(a.into(), false).unwrap();
    let view = world.hierarchy();
    assert!(view.is_enabled(c) && !view.is_enabled(a));
    assert!(view.is_active(root) && view.is_active(b));
    assert!(!view.is_active(a) && !view.is_active(c) && !view.is_active(d));
    for entity in [root, a, b, c, d] {
        assert_eq!(
            view.is_active(entity),
            world.is_active(entity.into()).unwrap()
        );
    }
}

#[test]
fn the_view_follows_the_scene_through_changes() {
    let (mut world, [root, a, b, c, d]) = sample();
    world.set_parent(c.into(), Some(b.into())).unwrap();
    world.set_parent(a.into(), None).unwrap();
    let view = world.hierarchy();
    assert_eq!(view.roots(), [root, a]);
    assert_eq!(view.children(b), [c]);
    assert_eq!(view.children(a), []);
    assert_eq!(view.ancestors(d).collect::<Vec<_>>(), [c, b, root]);
}

// A small deterministic generator, so that no dependency is needed.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, below: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % below
    }
}

#[test]
fn the_view_agrees_with_the_scene_trait_on_random_forests() {
    for seed in 0..(if cfg!(miri) { 2 } else { 20 }) {
        let mut random = Lcg(seed);
        let mut world = World::new();
        let mut entities: Vec<Entity> = Vec::new();
        for _ in 0..(if cfg!(miri) { 20 } else { 60 }) {
            let parent = (!entities.is_empty() && random.next(4) != 0)
                .then(|| entities[random.next(entities.len())]);
            let mut desc = ObjectDesc::default();
            if let Some(parent) = parent {
                desc = desc.with_parent(parent.into());
            }
            let entity = world.spawn_desc(desc).unwrap();
            entities.push(entity);
        }
        for _ in 0..30 {
            let entity = entities[random.next(entities.len())];
            match random.next(3) {
                0 => {
                    let parent = entities[random.next(entities.len())];
                    let _ = world.set_parent(entity.into(), Some(parent.into()));
                }
                1 => world.set_parent(entity.into(), None).unwrap(),
                _ => world
                    .set_enabled(entity.into(), random.next(2) == 0)
                    .unwrap(),
            }
        }
        let view = world.hierarchy();
        let roots: Vec<Entity> = world.roots().into_iter().map(Entity::from).collect();
        assert_eq!(view.roots(), roots, "seed {seed}");
        for &entity in &entities {
            let id = entity.into();
            let parent = world.parent(id).unwrap().map(Entity::from);
            let children: Vec<Entity> = world
                .children(id)
                .unwrap()
                .into_iter()
                .map(Entity::from)
                .collect();
            assert_eq!(view.parent(entity), parent, "seed {seed}");
            assert_eq!(view.children(entity), children, "seed {seed}");
            assert_eq!(view.is_active(entity), world.is_active(id).unwrap());
            // Walking down from a root reaches every entity under it exactly once.
            let below = view.descendants(entity).count();
            let by_hand = {
                let mut count = 0;
                let mut stack = children.clone();
                while let Some(current) = stack.pop() {
                    count += 1;
                    stack.extend_from_slice(view.children(current));
                }
                count
            };
            assert_eq!(below, by_hand, "seed {seed}");
        }
    }
}

// As a system parameter.

fn pool(workers: usize) -> ThreadPool {
    ThreadPool::new(PoolConfig::new().with_workers(WorkerCount::Exact(workers))).unwrap()
}

fn write_depths(hierarchy: Hierarchy, mut depths: Query<(Entity, &mut Depth)>) {
    for (entity, mut depth) in &mut depths {
        depth.0 = hierarchy.depth(entity).unwrap_or(usize::MAX);
    }
}

#[test]
fn a_system_reads_the_hierarchy_and_runs_in_parallel_with_others() {
    let (mut world, entities) = sample();
    for &entity in &entities {
        world.insert(entity, Depth(99)).unwrap();
    }
    world.insert_resource(Order::default());
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    schedule
        .add_named_system("update", "depths", write_depths)
        .unwrap();
    // Two systems that only read the hierarchy never conflict with each other, nor with a writer of other data.
    schedule
        .add_named_system(
            "update",
            "roots",
            |hierarchy: Hierarchy, mut order: ResMut<Order>| {
                order.0 = hierarchy.roots().to_vec();
            },
        )
        .unwrap();
    schedule
        .add_named_system("update", "peek", |_: Hierarchy| {})
        .unwrap();
    assert_eq!(
        schedule.waves("update").unwrap(),
        vec![vec!["depths", "roots", "peek"]]
    );
    for pool in [None, Some(pool(3))] {
        for &entity in &entities {
            world.get_mut::<Depth>(entity).unwrap().0 = 99;
        }
        let report = schedule.run(&mut world, &frame(), pool.as_ref());
        assert!(report.is_ok());
        let depths: Vec<usize> = entities
            .iter()
            .map(|&entity| world.get::<Depth>(entity).unwrap().0)
            .collect();
        assert_eq!(depths, [0, 1, 1, 2, 3]);
        assert_eq!(world.resource::<Order>().unwrap().0, [entities[0]]);
    }
}

#[test]
fn a_reparent_by_command_is_seen_by_the_next_stage_not_by_the_same_one() {
    let (mut world, [root, a, _b, c, _d]) = sample();
    world.insert(c, Depth(0)).unwrap();
    let mut schedule = Schedule::new();
    schedule.add_stage("first").unwrap();
    schedule.add_stage("second").unwrap();
    schedule
        .add_system(
            "first",
            move |hierarchy: Hierarchy, mut commands: SystemCommands| {
                // Still under `a` while this stage runs.
                assert_eq!(hierarchy.parent(c), Some(a));
                commands.entity(c).clear_parent();
            },
        )
        .unwrap();
    schedule
        .add_system(
            "second",
            move |hierarchy: Hierarchy, mut depths: Query<&mut Depth>| {
                assert_eq!(hierarchy.parent(c), None);
                assert!(hierarchy.roots().contains(&c) && hierarchy.roots().contains(&root));
                for mut depth in &mut depths {
                    depth.0 = 1;
                }
            },
        )
        .unwrap();
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert_eq!(world.get::<Depth>(c).unwrap(), &Depth(1));
}
