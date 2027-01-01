//! Very deep and very wide scenes, and destroying many objects at once.

use std::panic::{AssertUnwindSafe, catch_unwind};

use object_system::data;
use object_system::{
    ComponentRegistrar, FrameContext, ObjectDesc, ObjectId, Scene, SceneError, SceneExt, Transform,
};
use oop::{Behaviour, OopScene, UpdateContext};
use reflection::{Reflect, TypeRegistry};

/// How many times it ran and was destroyed, on the object that counts.
#[derive(Default)]
struct Counts {
    destroyed: usize,
    /// The objects alive when the first `on_destroy` ran.
    alive_at_first_destroy: usize,
}

#[derive(Default, Reflect)]
#[reflect(name = "oop_hard::Unit")]
struct Unit {
    updates: u32,
    fail: bool,
}

impl Behaviour for Unit {
    fn update(&mut self, _: &mut UpdateContext<'_>) {
        self.updates += 1;
    }

    fn on_destroy(&mut self, cx: &mut UpdateContext<'_>) {
        let alive = cx.scene().object_count();
        if let Some(counts) = cx.resource_mut::<Counts>() {
            if counts.destroyed == 0 {
                counts.alive_at_first_destroy = alive;
            }
            counts.destroyed += 1;
        }
        assert!(!self.fail, "on purpose");
    }
}

/// Destroys its whole list through commands.
#[derive(Default, Reflect)]
#[reflect(name = "oop_hard::Reaper")]
struct Reaper {}

impl Behaviour for Reaper {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        for id in cx.scene().find_all::<Unit>() {
            cx.commands().destroy(id);
            cx.commands().destroy(id);
        }
    }
}

const SIZE: usize = if cfg!(miri) { 60 } else { 20_000 };

fn scene() -> OopScene {
    let mut scene = OopScene::new();
    scene.register_component::<Transform>().unwrap();
    scene.register_behaviour::<Unit>().unwrap();
    scene.register_behaviour::<Reaper>().unwrap();
    scene.insert_resource(Counts::default());
    scene
}

/// `SIZE` objects, each a child of the one before (`deep`) or all children of the first.
fn tree(scene: &mut OopScene, deep: bool) -> Vec<ObjectId> {
    let mut ids: Vec<ObjectId> = Vec::with_capacity(SIZE);
    for _ in 0..SIZE {
        let mut desc = ObjectDesc::new("o");
        desc.parent = if deep { ids.last() } else { ids.first() }.copied();
        let id = scene.create_object(desc).unwrap();
        scene.add(id, Unit::default()).unwrap();
        scene.add(id, Transform::IDENTITY).unwrap();
        ids.push(id);
    }
    ids
}

fn update(scene: &mut OopScene) {
    scene.update(&FrameContext::default().next(0.01)).unwrap();
}

#[test]
fn deep_and_wide_scenes_work_throughout() {
    let mut registry = TypeRegistry::new();
    registry.register::<Unit>().unwrap();
    registry.register::<Transform>().unwrap();
    for deep in [true, false] {
        let mut scene = scene();
        let ids = tree(&mut scene, deep);
        let last = ids[SIZE - 1];
        update(&mut scene);
        scene.set_enabled(ids[0], false).unwrap();
        assert!(!scene.is_active(last).unwrap());
        scene.set_enabled(ids[0], true).unwrap();
        assert!(scene.is_active(last).unwrap());
        update(&mut scene);
        assert_eq!(scene.get::<Unit>(last).unwrap().updates, 2);
        scene.check_integrity().unwrap();

        let saved = data::capture(&scene, &registry).unwrap();
        let mut loaded = self::scene();
        loaded.load_scene(&saved, &registry).unwrap();
        assert_eq!(loaded.object_count(), SIZE);

        scene.destroy_object(ids[0]).unwrap();
        assert_eq!(scene.object_count(), 0);
        assert_eq!(scene.resource::<Counts>().unwrap().destroyed, SIZE);
        scene.check_integrity().unwrap();
    }
}

#[test]
fn whether_an_object_is_active_follows_every_change() {
    let mut scene = scene();
    let off = scene
        .create_object(ObjectDesc::new("off").disabled())
        .unwrap();
    let child = scene
        .create_object(ObjectDesc::new("child").with_parent(off))
        .unwrap();
    let grandchild = scene
        .create_object(ObjectDesc::new("grandchild").with_parent(child))
        .unwrap();
    assert!(!scene.is_active(grandchild).unwrap());
    scene.set_parent(child, None).unwrap();
    assert!(scene.is_active(grandchild).unwrap());
    scene.set_enabled(grandchild, false).unwrap();
    scene.set_parent(child, Some(off)).unwrap();
    scene.set_enabled(off, true).unwrap();
    assert!(scene.is_active(child).unwrap());
    assert!(!scene.is_active(grandchild).unwrap());
    scene.check_integrity().unwrap();
}

#[test]
fn many_objects_are_destroyed_at_once() {
    let mut scene = scene();
    let ids = tree(&mut scene, false);
    let other = scene.create_object(ObjectDesc::new("stays")).unwrap();
    update(&mut scene);

    let unknown = scene.create_object(ObjectDesc::new("gone")).unwrap();
    scene.destroy_object(unknown).unwrap();
    assert!(matches!(
        scene.destroy_many(&[ids[1], unknown]),
        Err(SceneError::UnknownObject { .. })
    ));
    assert_eq!(scene.object_count(), SIZE + 1, "nothing was destroyed");

    // A child, its parent, and both again.
    scene
        .destroy_many(&[ids[2], ids[0], ids[2], ids[0]])
        .unwrap();
    assert_eq!(scene.objects(), [other]);
    let counts = scene.resource::<Counts>().unwrap();
    assert_eq!(counts.destroyed, SIZE);
    assert_eq!(
        counts.alive_at_first_destroy,
        SIZE + 1,
        "every behaviour is told before anything is removed"
    );
    scene.check_integrity().unwrap();
}

#[test]
fn destroy_commands_that_follow_one_another_are_done_as_one() {
    let mut scene = scene();
    let ids = tree(&mut scene, false);
    let reaper = scene.create_object(ObjectDesc::new("reaper")).unwrap();
    scene.add(reaper, Reaper::default()).unwrap();
    update(&mut scene);
    assert_eq!(scene.objects(), [reaper]);
    assert!(!scene.contains(ids[0]));
    assert_eq!(
        scene.resource::<Counts>().unwrap().alive_at_first_destroy,
        SIZE + 1
    );
    assert!(scene.take_command_errors().is_empty());
    scene.check_integrity().unwrap();
}

#[test]
fn a_panic_does_not_leave_a_batch_half_destroyed() {
    let mut scene = scene();
    let ids: Vec<ObjectId> = (0..3)
        .map(|index| {
            let id = scene.create_object(ObjectDesc::new("o")).unwrap();
            let unit = Unit {
                updates: 0,
                fail: index == 2,
            };
            scene.add(id, unit).unwrap();
            id
        })
        .collect();
    update(&mut scene);
    let caught = catch_unwind(AssertUnwindSafe(|| scene.destroy_many(&ids)));
    assert!(caught.is_err());
    assert_eq!(scene.object_count(), 0);
    scene.check_integrity().unwrap();
}
