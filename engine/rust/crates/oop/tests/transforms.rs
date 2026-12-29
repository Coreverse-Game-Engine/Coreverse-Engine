//! World transforms, moving objects without moving them in the world, and saving and loading.

use math::{Degrees, Quat, Vec3};
use object_system::{
    ComponentRegistrar, FrameContext, GlobalTransform, ObjectDesc, ObjectId, Scene, SceneError,
    SceneExt, Transform,
};
use oop::{Behaviour, OopScene, UpdateContext};
use reflection::{Reflect, TypeRegistry};

/// Moves its object along x in every update.
#[derive(Default, Reflect)]
#[reflect(name = "oop_tf::Walker")]
struct Walker {}

impl Behaviour for Walker {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        cx.get_mut::<Transform>().unwrap().translation.x += 1.0;
    }
}

#[derive(Default, Reflect)]
#[reflect(name = "oop_tf::Alpha")]
struct Alpha {}
impl Behaviour for Alpha {}

#[derive(Default, Reflect)]
#[reflect(name = "oop_tf::Zulu")]
struct Zulu {}
impl Behaviour for Zulu {}

fn scene() -> OopScene {
    let mut scene = OopScene::new();
    scene.register_component::<Transform>().unwrap();
    scene.register_behaviour::<Walker>().unwrap();
    scene.register_behaviour::<Alpha>().unwrap();
    scene.register_behaviour::<Zulu>().unwrap();
    scene
}

fn object(scene: &mut OopScene, parent: Option<ObjectId>, at: Option<Vec3>) -> ObjectId {
    let mut desc = ObjectDesc::new("o");
    desc.parent = parent;
    let id = scene.create_object(desc).unwrap();
    if let Some(at) = at {
        scene.add(id, Transform::from_translation(at)).unwrap();
    }
    id
}

fn position(scene: &OopScene, id: ObjectId) -> Vec3 {
    scene.global_transform(id).unwrap().translation()
}

fn close(a: Vec3, b: Vec3) -> bool {
    a.distance(b) < 1e-4
}

#[test]
fn an_update_brings_the_world_transforms_up_to_date() {
    let mut scene = scene();
    let parent = object(&mut scene, None, Some(Vec3::new(10.0, 0.0, 0.0)));
    scene.add(parent, Walker {}).unwrap();
    // An object without a Transform passes its parent's matrix on.
    let group = object(&mut scene, Some(parent), None);
    let child = object(&mut scene, Some(group), Some(Vec3::new(0.0, 2.0, 0.0)));
    assert_eq!(scene.global_transform(child), None);

    scene.update(&FrameContext::default().next(0.1)).unwrap();
    assert!(close(position(&scene, child), Vec3::new(11.0, 2.0, 0.0)));
    assert_eq!(scene.global_transform(group), None);

    scene.get_mut::<Transform>(parent).unwrap().translation.x = 0.0;
    assert!(
        close(position(&scene, child), Vec3::new(11.0, 2.0, 0.0)),
        "stale"
    );
    let now = scene.compute_global_transform(child).unwrap();
    assert!(close(now.translation(), Vec3::new(0.0, 2.0, 0.0)));
    scene.propagate_transforms();
    assert_eq!(scene.global_transform(child), Some(now));

    scene.remove::<Transform>(child).unwrap();
    scene.propagate_transforms();
    assert_eq!(scene.global_transform(child), None);
}

#[test]
fn a_move_can_keep_the_place_in_the_world() {
    let mut scene = scene();
    let turned = object(&mut scene, None, Some(Vec3::new(5.0, 0.0, 0.0)));
    scene.get_mut::<Transform>(turned).unwrap().rotation =
        Quat::from_axis_angle(Vec3::Y, Degrees(90.0_f32));
    let child = object(&mut scene, None, Some(Vec3::new(1.0, 2.0, 3.0)));
    let before = scene.compute_global_transform(child).unwrap();

    for parent in [Some(turned), None] {
        scene
            .set_parent_keeping_world_transform(child, parent)
            .unwrap();
        assert_eq!(scene.parent(child).unwrap(), parent);
        let after = scene.compute_global_transform(child).unwrap();
        assert!(close(after.translation(), before.translation()));
    }

    let flat = object(&mut scene, None, Some(Vec3::ZERO));
    scene.get_mut::<Transform>(flat).unwrap().scale = Vec3::ZERO;
    let local = *scene.get::<Transform>(child).unwrap();
    assert!(matches!(
        scene.set_parent_keeping_world_transform(child, Some(flat)),
        Err(SceneError::Unsupported { .. })
    ));
    assert_eq!(scene.parent(child).unwrap(), None);
    assert_eq!(*scene.get::<Transform>(child).unwrap(), local);
    assert!(matches!(
        scene.set_parent_keeping_world_transform(flat, Some(flat)),
        Err(SceneError::HierarchyCycle { .. } | SceneError::Unsupported { .. })
    ));
}

#[test]
fn saving_and_loading_keeps_the_order_of_components() {
    let mut scene = scene();
    let id = object(&mut scene, None, Some(Vec3::X));
    // Added against the order of their names: the order decides which updates first.
    scene.add(id, Zulu {}).unwrap();
    scene.add(id, Alpha {}).unwrap();
    let mut registry = TypeRegistry::new();
    registry.register::<Transform>().unwrap();
    registry.register::<Zulu>().unwrap();
    registry.register::<Alpha>().unwrap();
    registry.register::<GlobalTransform>().unwrap();

    let data = scene.save_scene(&registry).unwrap();
    let mut loaded = self::scene();
    let created = loaded.load_scene(&data, &registry).unwrap();
    assert_eq!(
        loaded.component_types(created[0]).unwrap(),
        scene.component_types(id).unwrap()
    );
}
