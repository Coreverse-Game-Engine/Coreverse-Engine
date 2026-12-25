//! The ECS world against the conformance suite of `object-system`.

use ecs::World;
use object_system::conformance;
use object_system::{ObjectDesc, ObjectModel, Scene, SceneExt};

#[test]
fn passes_the_conformance_suite() {
    conformance::run_all(World::new);
}

#[test]
fn reports_its_model_and_can_move_between_threads() {
    fn is_send<T: Send>() {}
    is_send::<World>();
    assert_eq!(World::new().model(), ObjectModel::Ecs);
}

#[test]
fn the_bookkeeping_stays_consistent_through_the_suite_operations() {
    // The suite cannot see inside a world, so the same kind of work is repeated here with the integrity check.
    let mut world = World::new();
    conformance::register_fixtures(&mut world);
    let root = world.create_object(ObjectDesc::new("root")).unwrap();
    let mut last = root;
    for level in 0..200 {
        last = world
            .create_object(ObjectDesc::new(level.to_string()).with_parent(last))
            .unwrap();
        if level % 3 == 0 {
            world.add(last, conformance::Marker).unwrap();
        }
        if level % 5 == 0 {
            world.add(last, conformance::Health::default()).unwrap();
        }
    }
    world.check_integrity().unwrap();
    world.destroy_object(root).unwrap();
    world.check_integrity().unwrap();
    assert_eq!(world.object_count(), 0);
}
