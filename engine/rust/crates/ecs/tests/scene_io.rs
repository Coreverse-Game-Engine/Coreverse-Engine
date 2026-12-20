//! Saving and loading a world as `SceneData`: the same results as the generic `capture` / `apply`, a load that
//! changes nothing when it fails, and fewer archetypes.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ecs::{Entity, GlobalTransform, World};
use event::EventBus;
use math::Vec3;
use object_system::conformance::{
    Health, Label, Marker, Scratch, Unregistered, fixture_registry, register_fixtures,
};
use object_system::data::{ComponentData, SceneData, SceneDataError, apply, capture};
use object_system::events::{ComponentAdded, ObjectCreated, ObjectReparented};
use object_system::reference::ReferenceScene;
use object_system::{ObjectDesc, ObjectModel, Scene, SceneError, Transform};
use reflection::TypeRegistry;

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

/// How many random worlds a test tries. Miri is thousands of times slower than a native run (one world of 80
/// objects takes about two minutes through reflection and serialization), so it gets one small world.
const fn seeds(native: u64) -> u64 {
    if cfg!(miri) { 1 } else { native }
}

/// The size of a random world: the native size, or a fifth of it (at least 8) under Miri.
const fn size(native: usize) -> usize {
    if cfg!(miri) {
        let small = native / 5;
        if small < 8 { 8 } else { small }
    } else {
        native
    }
}

fn registry() -> TypeRegistry {
    let mut registry = fixture_registry();
    registry.register::<Unregistered>().unwrap();
    registry
}

fn new_world() -> World {
    let mut world = World::new();
    register_fixtures(&mut world);
    world
}

/// A random forest of objects with random subsets of the fixture components.
fn random_world(seed: u64, count: usize) -> World {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut world = new_world();
    let mut entities: Vec<Entity> = Vec::new();
    for index in 0..count {
        let mut desc = ObjectDesc::new(format!("object {index}"));
        if !entities.is_empty() && rng.below(4) != 0 {
            desc = desc.with_parent(entities[rng.below(entities.len())].into());
        }
        if rng.below(5) == 0 {
            desc = desc.disabled();
        }
        let entity = world.spawn_desc(desc).unwrap();
        let n = rng.next();
        if rng.below(2) == 0 {
            world
                .insert(
                    entity,
                    Health {
                        current: n as i32,
                        max: (n >> 32) as i32,
                    },
                )
                .unwrap();
        }
        if rng.below(2) == 0 {
            world
                .insert(entity, Label(format!("label {}", n % 97)))
                .unwrap();
        }
        if rng.below(3) == 0 {
            world.insert(entity, Marker).unwrap();
        }
        if rng.below(3) == 0 {
            world.insert(entity, Scratch { value: n as u32 }).unwrap();
        }
        if rng.below(2) == 0 {
            world
                .insert(
                    entity,
                    Transform::from_translation(Vec3::new((n % 100) as f32, 0.5, -1.0)),
                )
                .unwrap();
        }
        entities.push(entity);
    }
    world
}

fn same_objects(a: &SceneData, b: &SceneData) -> bool {
    // `assert!` on a boolean: a difference would print two whole scenes.
    a.objects == b.objects
}

#[test]
fn saving_gives_exactly_what_the_generic_capture_gives() {
    let registry = registry();
    for seed in 0..seeds(30) {
        let world = random_world(seed, size(80));
        let fast = world.save_scene(&registry).unwrap();
        let generic = capture(&world, &registry).unwrap();
        assert!(fast == generic, "seed {seed}");
        assert_eq!(fast.model, ObjectModel::Ecs);
    }
}

#[test]
fn loading_gives_the_same_world_as_the_generic_apply() {
    let registry = registry();
    for seed in 0..seeds(30) {
        let original = random_world(seed, size(80));
        let data = original.save_scene(&registry).unwrap();

        let mut fast = new_world();
        let created = fast.load_scene(&data, &registry).unwrap();
        let mut generic = new_world();
        apply(&mut generic, &data, &registry).unwrap();

        assert_eq!(created.len(), data.objects.len());
        for (entity, object) in created.iter().zip(&data.objects) {
            assert_eq!(fast.uuid((*entity).into()).unwrap(), object.uuid);
        }
        assert!(fast.save_scene(&registry).unwrap() == data, "seed {seed}");
        assert!(capture(&generic, &registry).unwrap() == data, "seed {seed}");
        assert_eq!(fast.len(), generic.len());
        fast.check_integrity().unwrap();
        // Transient components are not in the data, so not in the copy.
        for entity in fast.entities() {
            assert!(!fast.has::<Scratch>(entity).unwrap());
        }
    }
}

#[test]
fn data_with_children_before_their_parents_loads_like_apply_does() {
    let registry = registry();
    let original = random_world(5, size(60));
    let mut data = original.save_scene(&registry).unwrap();
    data.objects.reverse();

    let mut fast = new_world();
    fast.load_scene(&data, &registry).unwrap();
    let mut generic = new_world();
    apply(&mut generic, &data, &registry).unwrap();
    assert!(
        fast.save_scene(&registry).unwrap() == capture(&generic, &registry).unwrap(),
        "the same hierarchy and the same order of children"
    );
    fast.check_integrity().unwrap();
}

#[test]
fn json_text_round_trips() {
    let registry = registry();
    let original = random_world(11, size(50));
    let text = original.save_scene_json(&registry).unwrap();
    let mut copy = new_world();
    copy.load_scene_json(&text, &registry).unwrap();
    // JSON has one number kind; the copy is compared as data, after both went through the same types.
    assert!(
        copy.save_scene(&registry).unwrap() == original.save_scene(&registry).unwrap(),
        "{text}"
    );
    assert!(matches!(
        copy.load_scene_json("{ not a scene", &registry),
        Err(SceneDataError::Read(_))
    ));
}

#[test]
fn a_scene_goes_to_the_reference_model_and_back() {
    let registry = registry();
    let original = random_world(3, size(70));
    let data = original.save_scene(&registry).unwrap();

    let mut other = ReferenceScene::new();
    register_fixtures(&mut other);
    apply(&mut other, &data, &registry).unwrap();
    let from_other = capture(&other, &registry).unwrap();
    assert!(same_objects(&from_other, &data));

    let mut back = new_world();
    back.load_scene(&from_other, &registry).unwrap();
    assert!(same_objects(&back.save_scene(&registry).unwrap(), &data));
}

#[test]
fn a_failed_load_changes_nothing_and_announces_nothing() {
    let registry = registry();
    let original = random_world(2, size(40));
    let good = original.save_scene(&registry).unwrap();
    assert!(good.objects.len() > 5);

    let created = Arc::new(AtomicUsize::new(0));
    let bus = EventBus::new();
    let counter = Arc::clone(&created);
    let _created = bus.subscribe(move |_: &ObjectCreated| {
        counter.fetch_add(1, Ordering::Relaxed);
    });
    let counter = Arc::clone(&created);
    let _added = bus.subscribe(move |_: &ComponentAdded| {
        counter.fetch_add(1, Ordering::Relaxed);
    });

    let mut world = new_world();
    world.spawn_desc(ObjectDesc::new("already here")).unwrap();
    world.set_event_bus(Some(bus));
    let before = world.save_scene(&registry).unwrap();
    let archetypes = world.archetype_count();

    let unchanged = |world: &World| {
        world.save_scene(&registry).unwrap() == before
            && world.archetype_count() == archetypes
            && created.load(Ordering::Relaxed) == 0
    };

    // A component type nobody knows, in the last object: everything before it was built already.
    let mut unknown = good.clone();
    unknown
        .objects
        .last_mut()
        .unwrap()
        .components
        .push(ComponentData {
            type_path: "no::SuchType".into(),
            value: serialization::Value::Null,
        });
    assert!(matches!(
        world.load_scene(&unknown, &registry),
        Err(SceneDataError::UnregisteredComponent { .. })
    ));
    assert!(unchanged(&world));

    // A type the registry knows and the world does not.
    let mut foreign = good.clone();
    foreign
        .objects
        .last_mut()
        .unwrap()
        .components
        .push(ComponentData {
            type_path: "object_system::conformance::Unregistered".into(),
            value: serialization::to_value(&registry, &Unregistered { value: 1 }).unwrap(),
        });
    assert!(matches!(
        world.load_scene(&foreign, &registry),
        Err(SceneDataError::Scene(
            SceneError::ComponentNotRegistered { .. }
        ))
    ));
    assert!(unchanged(&world));

    // A value of the wrong shape.
    let mut broken = good.clone();
    let object = broken
        .objects
        .iter_mut()
        .rev()
        .find(|object| !object.components.is_empty())
        .unwrap();
    object.components[0].value = serialization::Value::String("not a struct".into());
    assert!(matches!(
        world.load_scene(&broken, &registry),
        Err(SceneDataError::ComponentRead { .. })
    ));
    assert!(unchanged(&world));

    // A persistent id that the world has, found in the last object.
    let taken = world.uuid(world.entities()[0].into()).unwrap();
    let mut clash = good.clone();
    clash.objects.last_mut().unwrap().uuid = taken;
    assert!(matches!(
        world.load_scene(&clash, &registry),
        Err(SceneDataError::Scene(SceneError::DuplicateUuid { .. }))
    ));
    assert!(unchanged(&world));

    // Data that contradicts itself.
    let mut looped = good.clone();
    let last = looped.objects.len() - 1;
    looped.objects[last].parent = Some(looped.objects[last].uuid);
    assert!(matches!(
        world.load_scene(&looped, &registry),
        Err(SceneDataError::ParentCycle { .. })
    ));
    assert!(unchanged(&world));
    world.check_integrity().unwrap();

    // And the good data still loads afterwards, with its events.
    world.load_scene(&good, &registry).unwrap();
    assert!(created.load(Ordering::Relaxed) > good.objects.len());
    assert_eq!(world.len(), good.objects.len() + 1);
    world.check_integrity().unwrap();
}

#[test]
fn a_load_adds_to_what_is_there_and_reuses_freed_slots() {
    let registry = registry();
    let original = random_world(9, size(30));
    let data = original.save_scene(&registry).unwrap();

    let mut world = random_world(100, size(20));
    // Make free slots: despawn some roots and everything under them.
    for root in world
        .hierarchy()
        .roots()
        .iter()
        .take(3)
        .copied()
        .collect::<Vec<_>>()
    {
        world.despawn(root).unwrap();
    }
    let before = world.len();
    let created = world.load_scene(&data, &registry).unwrap();
    assert_eq!(world.len(), before + data.objects.len());
    for (entity, object) in created.iter().zip(&data.objects) {
        assert_eq!(world.uuid((*entity).into()).unwrap(), object.uuid);
        assert_eq!(world.name((*entity).into()).unwrap(), object.name);
    }
    world.check_integrity().unwrap();
}

#[test]
fn loading_makes_only_the_final_archetypes() {
    let registry = registry();
    let mut original = new_world();
    for index in 0..(if cfg!(miri) { 10 } else { 300 }) {
        let entity = original
            .spawn_desc(ObjectDesc::new(format!("o{index}")))
            .unwrap();
        original.insert(entity, Health::default()).unwrap();
        original.insert(entity, Label("x".into())).unwrap();
        original.insert(entity, Marker).unwrap();
        original.insert(entity, Transform::IDENTITY).unwrap();
    }
    let data = original.save_scene(&registry).unwrap();

    let mut fast = new_world();
    fast.load_scene(&data, &registry).unwrap();
    // The empty archetype and the one that all 300 objects share.
    assert_eq!(fast.archetype_count(), 2);
    let mut generic = new_world();
    apply(&mut generic, &data, &registry).unwrap();
    assert!(
        generic.archetype_count() > fast.archetype_count(),
        "the generic path leaves the in-between archetypes behind ({})",
        generic.archetype_count()
    );
}

#[test]
fn the_load_announces_what_the_generic_path_announces() {
    let registry = registry();
    let original = random_world(4, size(40));
    let mut data = original.save_scene(&registry).unwrap();
    let components: usize = data
        .objects
        .iter()
        .map(|object| object.components.len())
        .sum();
    // Children before parents: every object with a later parent is announced as moved.
    data.objects.reverse();
    let deferred = {
        let mut seen = std::collections::HashSet::new();
        let mut count = 0;
        for object in &data.objects {
            if object.parent.is_some_and(|parent| !seen.contains(&parent)) {
                count += 1;
            }
            seen.insert(object.uuid);
        }
        count
    };

    let counts = |world: &mut World| {
        let created = Arc::new(AtomicUsize::new(0));
        let added = Arc::new(AtomicUsize::new(0));
        let moved = Arc::new(AtomicUsize::new(0));
        let bus = EventBus::new();
        let (a, b, c) = (Arc::clone(&created), Arc::clone(&added), Arc::clone(&moved));
        let subscriptions = (
            bus.subscribe(move |_: &ObjectCreated| {
                a.fetch_add(1, Ordering::Relaxed);
            }),
            bus.subscribe(move |_: &ComponentAdded| {
                b.fetch_add(1, Ordering::Relaxed);
            }),
            bus.subscribe(move |_: &ObjectReparented| {
                c.fetch_add(1, Ordering::Relaxed);
            }),
        );
        world.set_event_bus(Some(bus));
        (created, added, moved, subscriptions)
    };

    let mut fast = new_world();
    let (created, added, moved, _keep) = counts(&mut fast);
    fast.load_scene(&data, &registry).unwrap();
    assert_eq!(created.load(Ordering::Relaxed), data.objects.len());
    assert_eq!(added.load(Ordering::Relaxed), components);
    assert_eq!(moved.load(Ordering::Relaxed), deferred);
}

#[test]
fn a_scene_holds_no_resources_and_no_world_matrices() {
    let registry = registry();
    let mut world = random_world(8, size(40));
    world.insert_resource(String::from("not saved"));
    world.propagate_transforms().unwrap();
    assert!(world.query::<&GlobalTransform>().next().is_some());
    let data = world.save_scene(&registry).unwrap();
    assert!(
        data.objects
            .iter()
            .flat_map(|object| &object.components)
            .all(|component| !component.type_path.contains("GlobalTransform"))
    );
    assert!(!data.to_json_string().unwrap().contains("GlobalTransform"));

    let mut copy = new_world();
    copy.load_scene(&data, &registry).unwrap();
    assert!(copy.resource::<String>().is_none());
    assert!(copy.query::<&GlobalTransform>().next().is_none());
    copy.propagate_transforms().unwrap();
    for entity in copy.entities() {
        let uuid = copy.uuid(entity.into()).unwrap();
        let original = world.find_by_uuid(uuid).map(Entity::from).unwrap();
        assert!(
            copy.get::<GlobalTransform>(entity).ok() == world.get::<GlobalTransform>(original).ok()
        );
    }
}

#[test]
fn a_very_deep_hierarchy_saves_and_loads_without_recursion() {
    let registry = registry();
    let depth = if cfg!(miri) { 60 } else { 5_000 };
    let mut world = new_world();
    let mut parent: Option<Entity> = None;
    for index in 0..depth {
        let mut desc = ObjectDesc::new(format!("level {index}"));
        if let Some(parent) = parent {
            desc = desc.with_parent(parent.into());
        }
        let entity = world.spawn_desc(desc).unwrap();
        world.insert(entity, Marker).unwrap();
        parent = Some(entity);
    }
    let data = world.save_scene(&registry).unwrap();
    assert_eq!(data.objects.len(), depth);
    let mut copy = new_world();
    copy.load_scene(&data, &registry).unwrap();
    assert!(copy.save_scene(&registry).unwrap() == data);
    copy.check_integrity().unwrap();
}

#[test]
fn saving_fails_for_a_type_the_registry_does_not_know() {
    let mut world = new_world();
    let entity = world.spawn();
    world.insert(entity, Health::default()).unwrap();
    let empty = TypeRegistry::new();
    assert!(matches!(
        world.save_scene(&empty),
        Err(SceneDataError::UnregisteredComponent { .. })
    ));
}
