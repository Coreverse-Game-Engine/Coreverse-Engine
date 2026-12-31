//! The classic model against the conformance suite of `object-system`.

use object_system::conformance;
use oop::OopScene;

#[test]
fn passes_the_conformance_suite() {
    conformance::run_all(OopScene::new);
}

#[test]
fn reports_its_model_and_can_move_between_threads() {
    use object_system::{ObjectModel, Scene};
    fn is_send<T: Send>() {}
    is_send::<OopScene>();
    assert_eq!(OopScene::new().model(), ObjectModel::Oop);
}

#[test]
fn can_be_read_from_several_threads() {
    fn shared<T: Sync>() {}
    shared::<OopScene>();
}
