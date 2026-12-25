//! The typed API of the world, and the storage underneath it.

use ecs::{Entity, World};
use object_system::{ComponentRegistrar, ObjectDesc, ObjectId, Scene, SceneError};
use reflection::Reflect;

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_tests::Position")]
struct Position {
    x: i32,
    y: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_tests::Velocity")]
struct Velocity {
    dx: i32,
    dy: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_tests::Tag")]
struct Tag(String);

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_tests::Clashing")]
struct ClashingA(u8);

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_tests::Clashing")]
struct ClashingB(u16);

#[test]
fn spawn_insert_get_remove() {
    let mut world = World::new();
    let e = world.spawn();
    assert!(world.contains(e) && world.len() == 1 && !world.is_empty());
    assert!(!world.has::<Position>(e).unwrap());

    world.insert(e, Position { x: 1, y: 2 }).unwrap();
    assert_eq!(world.get::<Position>(e).unwrap(), &Position { x: 1, y: 2 });
    world.get_mut::<Position>(e).unwrap().x = 10;
    assert_eq!(world.get::<Position>(e).unwrap().x, 10);

    assert_eq!(
        world.insert(e, Position::default()),
        Err(SceneError::ComponentExists {
            object: e.into(),
            type_path: "ecs_tests::Position".into()
        })
    );
    world.remove::<Position>(e).unwrap();
    assert!(!world.has::<Position>(e).unwrap());
    assert!(matches!(
        world.get::<Position>(e),
        Err(SceneError::ComponentMissing { .. })
    ));
    assert!(matches!(
        world.remove::<Position>(e),
        Err(SceneError::ComponentMissing { .. })
    ));
    world.check_integrity().unwrap();
}

#[test]
fn the_typed_insert_registers_a_new_type_but_the_scene_side_does_not() {
    let mut world = World::new();
    let e = world.spawn();
    assert_eq!(world.component_type_count(), 0);
    assert!(world.component_id::<Position>().is_none());

    // Through the scene contract an unregistered type is refused.
    let object = ObjectId::from(e);
    assert!(matches!(
        world.add_component(object, Box::new(Position::default())),
        Err(SceneError::ComponentNotRegistered { .. })
    ));
    assert_eq!(
        world.component_type_count(),
        0,
        "a refusal registers nothing"
    );

    // The typed API registers it, and then the scene side accepts it too.
    world.insert(e, Position::default()).unwrap();
    assert_eq!(world.component_type_count(), 1);
    assert_eq!(world.component_id::<Position>().unwrap().index(), 0);
    let other = world.spawn();
    world
        .add_component(other.into(), Box::new(Position { x: 5, y: 5 }))
        .unwrap();
    assert_eq!(world.get::<Position>(other).unwrap().x, 5);

    // Registering explicitly, again, is fine and keeps the id.
    let id = world.register::<Position>().unwrap();
    assert_eq!(Some(id), world.component_id::<Position>());
    world.register_component::<Position>().unwrap();
    assert_eq!(world.component_type_count(), 1);
}

#[test]
fn two_types_with_one_type_key_clash() {
    let mut world = World::new();
    let e = world.spawn();
    world.insert(e, ClashingA(1)).unwrap();
    let other = world.spawn();
    assert!(matches!(
        world.insert(other, ClashingB(2)),
        Err(SceneError::Unsupported { .. })
    ));
    assert!(!world.has::<ClashingA>(other).unwrap());
    world.check_integrity().unwrap();
}

#[test]
fn entities_with_the_same_components_share_an_archetype_and_others_move_independently() {
    let mut world = World::new();
    assert_eq!(
        world.archetype_count(),
        1,
        "the empty archetype exists from the start"
    );

    let a = world.spawn();
    let b = world.spawn();
    let c = world.spawn();
    for (entity, value) in [(a, 1), (b, 2), (c, 3)] {
        world.insert(entity, Position { x: value, y: 0 }).unwrap();
    }
    assert_eq!(world.archetype_count(), 2, "one archetype for {{Position}}");

    // Moving the first entity away swaps the last one into its row; the others must still read their own data.
    world.insert(a, Velocity { dx: 9, dy: 9 }).unwrap();
    assert_eq!(world.archetype_count(), 3);
    world.check_integrity().unwrap();
    for (entity, value) in [(a, 1), (b, 2), (c, 3)] {
        assert_eq!(world.get::<Position>(entity).unwrap().x, value);
    }
    assert_eq!(world.get::<Velocity>(a).unwrap().dx, 9);

    // The same set reached by another order of insertion is the same archetype.
    world.insert(b, Velocity::default()).unwrap();
    assert_eq!(world.archetype_count(), 3);
    let d = world.spawn();
    world.insert(d, Velocity::default()).unwrap();
    world.insert(d, Position::default()).unwrap();
    assert_eq!(
        world.archetype_count(),
        4,
        "{{Velocity}} alone is new; {{Position, Velocity}} is not"
    );

    world.remove::<Position>(c).unwrap();
    assert_eq!(world.get::<Position>(a).unwrap().x, 1);
    assert_eq!(world.get::<Position>(b).unwrap().x, 2);
    assert!(!world.has::<Position>(c).unwrap());
    world.check_integrity().unwrap();
}

#[test]
fn despawning_keeps_the_remaining_entities_intact() {
    let mut world = World::new();
    let entities: Vec<Entity> = (0..50)
        .map(|n| {
            let e = world.spawn();
            world.insert(e, Position { x: n, y: -n }).unwrap();
            if n % 2 == 0 {
                world.insert(e, Tag(format!("tag{n}"))).unwrap();
            }
            e
        })
        .collect();
    for (n, &e) in entities.iter().enumerate().step_by(3) {
        world.despawn(e).unwrap();
        assert!(!world.contains(e), "{n}");
    }
    world.check_integrity().unwrap();
    for (n, &e) in entities.iter().enumerate() {
        let n = n as i32;
        if n % 3 == 0 {
            assert!(matches!(
                world.get::<Position>(e),
                Err(SceneError::UnknownObject { .. })
            ));
        } else {
            assert_eq!(world.get::<Position>(e).unwrap(), &Position { x: n, y: -n });
            assert_eq!(world.has::<Tag>(e).unwrap(), n % 2 == 0);
        }
    }
}

#[test]
fn a_stale_entity_is_refused_even_after_its_slot_is_reused() {
    let mut world = World::new();
    let old = world.spawn();
    world.insert(old, Position::default()).unwrap();
    world.despawn(old).unwrap();
    let new = world.spawn();
    assert_eq!(new.index(), old.index(), "the slot is reused");
    assert_ne!(new, old);
    assert!(matches!(
        world.get::<Position>(old),
        Err(SceneError::UnknownObject { .. })
    ));
    assert!(matches!(
        world.insert(old, Tag::default()),
        Err(SceneError::UnknownObject { .. })
    ));
    assert!(matches!(
        world.despawn(old),
        Err(SceneError::UnknownObject { .. })
    ));
    assert!(
        !world.has::<Position>(new).unwrap(),
        "the new entity has nothing of the old one"
    );
    world.check_integrity().unwrap();
}

#[test]
fn entities_and_object_ids_are_the_same_names() {
    let mut world = World::new();
    let e = world.spawn_desc(ObjectDesc::new("named")).unwrap();
    let object = ObjectId::from(e);
    assert_eq!(Entity::from(object), e);
    assert_eq!(world.name(object).unwrap(), "named");
    assert_eq!(e.to_string(), object.to_string());
}

#[test]
fn despawning_a_parent_despawns_its_children_and_their_components() {
    let mut world = World::new();
    let parent = world.spawn();
    let child = world
        .spawn_desc(ObjectDesc::new("child").with_parent(parent.into()))
        .unwrap();
    world.insert(child, Position::default()).unwrap();
    let survivor = world.spawn();
    world.insert(survivor, Position { x: 4, y: 4 }).unwrap();

    world.despawn(parent).unwrap();
    assert!(!world.contains(child));
    assert_eq!(world.entities(), vec![survivor]);
    assert_eq!(world.get::<Position>(survivor).unwrap().x, 4);
    world.check_integrity().unwrap();
}

#[test]
fn the_same_operations_give_the_same_entities_in_the_same_order() {
    fn run() -> Vec<Entity> {
        let mut world = World::new();
        let es: Vec<Entity> = (0..20).map(|_| world.spawn()).collect();
        for &e in es.iter().step_by(4) {
            world.despawn(e).unwrap();
        }
        for _ in 0..5 {
            world.spawn();
        }
        world.entities()
    }
    assert_eq!(run(), run());
}

#[test]
fn many_entities_move_between_archetypes_correctly() {
    let mut world = World::new();
    let count = if cfg!(miri) { 100 } else { 5_000 };
    let entities: Vec<Entity> = (0..count).map(|_| world.spawn()).collect();
    for (n, &e) in entities.iter().enumerate() {
        world.insert(e, Position { x: n as i32, y: 0 }).unwrap();
        if n % 2 == 0 {
            world
                .insert(
                    e,
                    Velocity {
                        dx: n as i32,
                        dy: 1,
                    },
                )
                .unwrap();
        }
        if n % 3 == 0 {
            world.insert(e, Tag(n.to_string())).unwrap();
        }
    }
    for (n, &e) in entities.iter().enumerate() {
        if n % 5 == 0 {
            world.remove::<Position>(e).unwrap();
        }
    }
    world.check_integrity().unwrap();
    for (n, &e) in entities.iter().enumerate() {
        assert_eq!(world.has::<Position>(e).unwrap(), n % 5 != 0);
        if n % 5 != 0 {
            assert_eq!(world.get::<Position>(e).unwrap().x, n as i32);
        }
        if n % 2 == 0 {
            assert_eq!(world.get::<Velocity>(e).unwrap().dx, n as i32);
        }
        if n % 3 == 0 {
            assert_eq!(world.get::<Tag>(e).unwrap().0, n.to_string());
        }
    }
    // Position x Velocity x Tag with and without Position: at most eight archetypes plus the empty one.
    assert!(world.archetype_count() <= 9, "{}", world.archetype_count());
}
