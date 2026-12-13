//! The reference scene through the public API only: what a model crate's own conformance test looks like.

use object_system::conformance;
use object_system::reference::ReferenceScene;
use object_system::{ObjectDesc, ObjectModel, Scene};

#[test]
fn the_whole_suite_runs_through_the_public_api() {
    conformance::run_all(ReferenceScene::new);
}

#[test]
fn a_scene_works_as_a_trait_object() {
    let mut scene: Box<dyn Scene> = Box::new(ReferenceScene::new());
    let object = scene.create_object(ObjectDesc::new("boxed")).unwrap();
    assert_eq!(scene.name(object).unwrap(), "boxed");
    assert_eq!(scene.model(), ObjectModel::Ecs);
}
