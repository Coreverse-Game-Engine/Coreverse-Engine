//! Queries: what they visit, in which order, what they may change, and what they refuse.

use ecs::{Access, Entity, QueryError, With, Without, World};
use object_system::Scene;
use reflection::{Reflect, Typed};

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_query_tests::Position")]
struct Position {
    x: i32,
    y: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_query_tests::Velocity")]
struct Velocity {
    dx: i32,
    dy: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_query_tests::Tag")]
struct Tag(String);

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_query_tests::Frozen")]
struct Frozen;

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_query_tests::NeverUsed")]
struct NeverUsed;

fn key<T: Typed>() -> reflection::TypeKey {
    T::static_type_info().key()
}

/// Ten entities: `n` has a Position always, a Velocity if `n` is even, a Tag if `n` is a multiple of 3, and
/// Frozen if `n` is a multiple of 5.
fn sample() -> (World, Vec<Entity>) {
    let mut world = World::new();
    let entities = (0..10)
        .map(|n| {
            let e = world.spawn();
            world.insert(e, Position { x: n, y: -n }).unwrap();
            if n % 2 == 0 {
                world.insert(e, Velocity { dx: n, dy: 1 }).unwrap();
            }
            if n % 3 == 0 {
                world.insert(e, Tag(format!("t{n}"))).unwrap();
            }
            if n % 5 == 0 {
                world.insert(e, Frozen).unwrap();
            }
            e
        })
        .collect();
    (world, entities)
}

fn sorted(mut entities: Vec<Entity>) -> Vec<Entity> {
    entities.sort();
    entities
}

#[test]
fn a_query_visits_the_entities_that_have_everything_it_asks_for() {
    let (world, es) = sample();
    let both: Vec<Entity> = world
        .query::<(Entity, &Position, &Velocity)>()
        .map(|(e, _, _)| e)
        .collect();
    assert_eq!(sorted(both), vec![es[0], es[2], es[4], es[6], es[8]]);

    let all: Vec<Entity> = world.query::<Entity>().collect();
    assert_eq!(sorted(all), es);

    let positions: i32 = world.query::<&Position>().map(|p| p.x).sum();
    assert_eq!(positions, 45);

    let (e, tag) = world
        .query::<(Entity, &Tag)>()
        .find(|(_, tag)| tag.0 == "t9")
        .unwrap();
    assert_eq!(e, es[9]);
    assert_eq!(tag.0, "t9");
}

#[test]
fn a_mutable_query_changes_components_in_place() {
    let (mut world, es) = sample();
    for (mut position, velocity) in world.query_mut::<(&mut Position, &Velocity)>().unwrap() {
        position.x += velocity.dx * 10;
        position.y += velocity.dy;
    }
    for (n, &e) in es.iter().enumerate() {
        let n = n as i32;
        let moved = n % 2 == 0;
        let expected = Position {
            x: n + if moved { n * 10 } else { 0 },
            y: -n + i32::from(moved),
        };
        assert_eq!(world.get::<Position>(e).unwrap(), &expected, "{n}");
    }
    world.check_integrity().unwrap();
}

#[test]
fn optional_data_is_none_where_the_component_is_missing() {
    let (mut world, es) = sample();
    let seen: Vec<(Entity, Option<i32>)> = world
        .query::<(Entity, Option<&Velocity>)>()
        .map(|(e, v)| (e, v.map(|v| v.dx)))
        .collect();
    assert_eq!(seen.len(), 10);
    for (e, dx) in seen {
        let n = es.iter().position(|&other| other == e).unwrap() as i32;
        assert_eq!(dx, (n % 2 == 0).then_some(n));
    }

    for (position, velocity) in world
        .query_mut::<(&Position, Option<&mut Velocity>)>()
        .unwrap()
    {
        if let Some(mut velocity) = velocity {
            velocity.dx = position.x * 100;
        }
    }
    assert_eq!(world.get::<Velocity>(es[4]).unwrap().dx, 400);
    assert!(
        !world.has::<Velocity>(es[3]).unwrap(),
        "an optional access adds nothing"
    );
}

#[test]
fn filters_narrow_without_handing_anything_out() {
    let (world, es) = sample();
    let frozen: Vec<Entity> = world.query_filtered::<Entity, With<Frozen>>().collect();
    assert_eq!(sorted(frozen), vec![es[0], es[5]]);

    let moving_not_tagged: Vec<Entity> = world
        .query_filtered::<Entity, (With<Velocity>, Without<Tag>)>()
        .collect();
    assert_eq!(sorted(moving_not_tagged), vec![es[2], es[4], es[8]]);

    let nothing_special: Vec<Entity> = world
        .query_filtered::<Entity, (Without<Velocity>, Without<Tag>, Without<Frozen>)>()
        .collect();
    assert_eq!(sorted(nothing_special), vec![es[1], es[7]]);
}

#[test]
fn a_mutable_query_may_have_a_filter_on_the_type_it_changes() {
    let (mut world, es) = sample();
    for mut position in world
        .query_filtered_mut::<&mut Position, With<Frozen>>()
        .unwrap()
    {
        position.x = 1000;
    }
    assert_eq!(world.get::<Position>(es[0]).unwrap().x, 1000);
    assert_eq!(world.get::<Position>(es[5]).unwrap().x, 1000);
    assert_eq!(world.get::<Position>(es[1]).unwrap().x, 1);
}

#[test]
fn types_the_world_has_never_seen_match_nothing_and_exclude_nothing() {
    let (mut world, es) = sample();
    assert_eq!(world.query::<&NeverUsed>().count(), 0);
    assert_eq!(world.query::<(Entity, &Position, &NeverUsed)>().count(), 0);
    assert_eq!(world.query_filtered::<Entity, With<NeverUsed>>().count(), 0);
    assert_eq!(
        world.query_filtered::<Entity, Without<NeverUsed>>().count(),
        es.len()
    );
    assert!(
        world
            .query::<Option<&NeverUsed>>()
            .all(|none| none.is_none())
    );
    assert_eq!(world.query_mut::<&mut NeverUsed>().unwrap().count(), 0);
    assert_eq!(world.component_type_count(), 4, "a query registers nothing");
}

#[test]
fn the_order_is_archetypes_in_creation_order_then_rows() {
    let mut world = World::new();
    let a = world.spawn();
    world.insert(a, Position { x: 1, y: 0 }).unwrap();
    let b = world.spawn();
    world.insert(b, Position { x: 2, y: 0 }).unwrap();
    world.insert(b, Velocity::default()).unwrap(); // b moves to {Position, Velocity}
    let c = world.spawn();
    world.insert(c, Position { x: 3, y: 0 }).unwrap();
    let d = world.spawn();
    world.insert(d, Velocity::default()).unwrap();
    world.insert(d, Position { x: 4, y: 0 }).unwrap(); // the same archetype as b

    // Archetypes in creation order: {Position} (a, c), {Position, Velocity} (b, d), {Velocity} (made on the way).
    let order: Vec<Entity> = world
        .query::<(Entity, &Position)>()
        .map(|(e, _)| e)
        .collect();
    assert_eq!(order, vec![a, c, b, d]);
    // The same operations again give the same order.
    let mut again = World::new();
    let a2 = again.spawn();
    again.insert(a2, Position { x: 1, y: 0 }).unwrap();
    let b2 = again.spawn();
    again.insert(b2, Position { x: 2, y: 0 }).unwrap();
    again.insert(b2, Velocity::default()).unwrap();
    let c2 = again.spawn();
    again.insert(c2, Position { x: 3, y: 0 }).unwrap();
    let d2 = again.spawn();
    again.insert(d2, Velocity::default()).unwrap();
    again.insert(d2, Position { x: 4, y: 0 }).unwrap();
    let order2: Vec<Entity> = again
        .query::<(Entity, &Position)>()
        .map(|(e, _)| e)
        .collect();
    assert_eq!(order2, order);
}

#[test]
fn a_type_asked_for_twice_with_a_write_is_refused() {
    let mut world = World::new();
    let e = world.spawn();
    world.insert(e, Position::default()).unwrap();
    let path = key::<Position>().path().to_owned();
    let conflict = QueryError::ConflictingAccess { type_path: path };

    assert_eq!(
        world.query_mut::<(&mut Position, &Position)>().err(),
        Some(conflict.clone())
    );
    assert_eq!(
        world.query_mut::<(&mut Position, &mut Position)>().err(),
        Some(conflict.clone())
    );
    assert_eq!(
        world
            .query_mut::<(&Position, Option<&mut Position>)>()
            .err(),
        Some(conflict.clone())
    );
    assert_eq!(
        world
            .entity_query_mut::<(&mut Position, &Position)>(e)
            .err(),
        Some(conflict)
    );

    // Two reads of one type are fine, and different types never conflict.
    assert_eq!(world.query::<(&Position, &Position)>().count(), 1);
    assert!(world.query_mut::<(&mut Position, &mut Velocity)>().is_ok());
}

#[test]
fn querying_one_entity() {
    let (mut world, es) = sample();
    let (position, velocity) = world
        .entity_query::<(&Position, &Velocity)>(es[4])
        .unwrap()
        .unwrap();
    assert_eq!((position.x, velocity.dx), (4, 4));
    assert!(
        world
            .entity_query::<(&Position, &Velocity)>(es[3])
            .unwrap()
            .is_none()
    );
    assert_eq!(
        world.entity_query::<(Entity, Option<&Tag>)>(es[3]).unwrap(),
        Some((es[3], Some(&Tag("t3".into()))))
    );
    assert_eq!(
        world.entity_query::<(Entity, Option<&Tag>)>(es[4]).unwrap(),
        Some((es[4], None))
    );

    if let Some(mut position) = world.entity_query_mut::<&mut Position>(es[7]).unwrap() {
        position.x = -7;
    }
    assert_eq!(world.get::<Position>(es[7]).unwrap().x, -7);
    assert_eq!(
        world.get::<Position>(es[6]).unwrap().x,
        6,
        "only the asked entity changed"
    );

    world.despawn(es[2]).unwrap();
    assert_eq!(
        world.entity_query::<Entity>(es[2]).err(),
        Some(QueryError::UnknownEntity { entity: es[2] })
    );
    assert_eq!(
        world.entity_query_mut::<&mut Position>(es[2]).err(),
        Some(QueryError::UnknownEntity { entity: es[2] })
    );
}

#[test]
fn queries_see_every_row_of_large_archetypes_and_survive_moves() {
    let mut world = World::new();
    let count: usize = if cfg!(miri) { 100 } else { 5_000 };
    let entities: Vec<Entity> = (0..count).map(|_| world.spawn()).collect();
    for (n, &e) in entities.iter().enumerate() {
        world.insert(e, Position { x: n as i32, y: 0 }).unwrap();
        if n % 2 == 0 {
            world.insert(e, Velocity { dx: 1, dy: 0 }).unwrap();
        }
    }
    for (mut position, velocity) in world.query_mut::<(&mut Position, &Velocity)>().unwrap() {
        position.y += velocity.dx;
    }
    let moved = world
        .query_filtered::<&Position, With<Velocity>>()
        .filter(|p| p.y == 1)
        .count();
    assert_eq!(moved, count.div_ceil(2));
    let still = world
        .query_filtered::<&Position, Without<Velocity>>()
        .filter(|p| p.y == 0)
        .count();
    assert_eq!(still, count / 2);
    assert_eq!(world.query::<Entity>().count(), count);
    world.check_integrity().unwrap();
}

#[test]
fn tuples_of_eight_work() {
    let mut world = World::new();
    let e = world.spawn();
    world.insert(e, Position::default()).unwrap();
    world.insert(e, Velocity::default()).unwrap();
    world.insert(e, Tag::default()).unwrap();
    world.insert(e, Frozen).unwrap();
    let found = world
        .query::<(
            Entity,
            &Position,
            &Velocity,
            &Tag,
            &Frozen,
            Option<&NeverUsed>,
            Entity,
            &Position,
        )>()
        .count();
    assert_eq!(found, 1);
}

#[test]
fn access_sets_describe_a_query_without_a_world() {
    let access = Access::of::<
        (&Position, &mut Velocity, Option<&Tag>, Option<&mut Frozen>),
        (With<NeverUsed>, Without<Tag>),
    >()
    .unwrap();
    assert_eq!(access.reads(), [key::<Position>(), key::<Tag>()]);
    assert_eq!(access.writes(), [key::<Velocity>(), key::<Frozen>()]);
    assert_eq!(
        access.required(),
        [key::<Position>(), key::<Velocity>(), key::<NeverUsed>()]
    );
    assert_eq!(access.excluded(), [key::<Tag>()]);
    assert!(!access.is_read_only());
    assert!(
        Access::of::<(&Position, Entity), ()>()
            .unwrap()
            .is_read_only()
    );
    assert_eq!(
        Access::of::<(&mut Position, &Position), ()>().err(),
        Some(QueryError::ConflictingAccess {
            type_path: key::<Position>().path().to_owned()
        })
    );
    // Two reads of one type name it once.
    assert_eq!(
        Access::of::<(&Position, &Position), ()>().unwrap().reads(),
        [key::<Position>()]
    );
}

#[test]
fn access_sets_tell_which_queries_can_run_together() {
    let read = Access::of::<&Position, ()>().unwrap();
    let read_too = Access::of::<(&Position, &Velocity), ()>().unwrap();
    let write = Access::of::<&mut Position, ()>().unwrap();
    let write_other = Access::of::<&mut Velocity, ()>().unwrap();
    let optional_write = Access::of::<Option<&mut Position>, ()>().unwrap();

    assert!(read.is_compatible(&read_too), "two readers");
    assert!(write.is_compatible(&write_other), "different types");
    assert!(
        !write.is_compatible(&read),
        "a writer and a reader of one type"
    );
    assert!(!read.is_compatible(&write));
    assert!(!write.is_compatible(&write), "two writers of one type");
    assert!(
        !optional_write.is_compatible(&read),
        "an optional write is still a write"
    );

    // The same type may be written by two queries when no entity can be in both.
    let frozen = Access::of::<&mut Position, With<Frozen>>().unwrap();
    let not_frozen = Access::of::<&mut Position, Without<Frozen>>().unwrap();
    let any = Access::of::<&mut Position, ()>().unwrap();
    assert!(frozen.is_compatible(&not_frozen));
    assert!(not_frozen.is_compatible(&frozen));
    assert!(!frozen.is_compatible(&any));
    // A required data type counts like With.
    let with_tag_data = Access::of::<(&mut Position, &Tag), ()>().unwrap();
    let without_tag = Access::of::<&mut Position, Without<Tag>>().unwrap();
    assert!(with_tag_data.is_compatible(&without_tag));
}

#[test]
fn a_query_never_hands_out_stale_or_destroyed_entities() {
    let (mut world, es) = sample();
    world.despawn(es[4]).unwrap();
    world.despawn(es[0]).unwrap();
    let seen: Vec<Entity> = world.query::<Entity>().collect();
    assert_eq!(seen.len(), 8);
    assert!(!seen.contains(&es[4]) && !seen.contains(&es[0]));
    let scene: &dyn Scene = &world;
    assert_eq!(scene.object_count(), 8);
}
