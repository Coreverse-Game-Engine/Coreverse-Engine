//! The rules of an update: what runs when behaviours change the scene, and what a panic leaves behind.

use std::panic::{AssertUnwindSafe, catch_unwind};

use object_system::{FrameContext, ObjectDesc, ObjectId, Scene, SceneError, SceneExt};
use oop::{Behaviour, OopScene, UpdateContext};
use reflection::Reflect;

/// Counts its updates.
#[derive(Default, Reflect)]
#[reflect(name = "oop_rules::Tick")]
struct Tick {
    count: u32,
}

impl Behaviour for Tick {
    fn update(&mut self, _: &mut UpdateContext<'_>) {
        self.count += 1;
    }
}

/// The object a [`Script`] acts on, by name.
fn named(scene: &OopScene, name: &str) -> ObjectId {
    scene
        .objects()
        .into_iter()
        .find(|&object| scene.name(object).unwrap() == name)
        .unwrap()
}

/// Does one thing to the scene, chosen by `action`.
#[derive(Default, Reflect)]
#[reflect(name = "oop_rules::Script")]
struct Script {
    action: String,
}

impl Behaviour for Script {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        let me = cx.object();
        let frame = *cx.frame();
        let scene = cx.scene();
        match self.action.as_str() {
            "add to later" => {
                let later = named(scene, "later");
                if !scene.has::<Tick>(later).unwrap() {
                    scene.add(later, Tick::default()).unwrap();
                }
            }
            "replace later" => {
                let later = named(scene, "later");
                scene.remove::<Tick>(later).unwrap();
                scene.add(later, Tick::default()).unwrap();
            }
            "disable self" => scene.set_enabled(me, false).unwrap(),
            "enable later" => {
                let later = named(scene, "later");
                scene.set_enabled(later, true).unwrap();
            }
            "disable later" => {
                let later = named(scene, "later");
                scene.set_enabled(later, false).unwrap();
            }
            "nested update" => {
                assert!(matches!(
                    scene.update(&frame),
                    Err(SceneError::Unsupported { .. })
                ));
                self.action = "refused".into();
            }
            "panic" => {
                self.action = "panicked".into();
                panic!("a behaviour that fails on purpose");
            }
            _ => {}
        }
    }
}

/// A scene with a `first` object running `action`, followed by an empty object `later`.
fn scene_with(action: &str) -> (OopScene, ObjectId, ObjectId) {
    let mut scene = OopScene::new();
    scene.register_behaviour::<Script>().unwrap();
    scene.register_behaviour::<Tick>().unwrap();
    let first = scene.create_object(ObjectDesc::new("first")).unwrap();
    scene
        .add(
            first,
            Script {
                action: action.into(),
            },
        )
        .unwrap();
    let later = scene.create_object(ObjectDesc::new("later")).unwrap();
    (scene, first, later)
}

fn frame() -> FrameContext {
    FrameContext::default().next(0.1)
}

fn ticks(scene: &OopScene, object: ObjectId) -> u32 {
    scene.get::<Tick>(object).unwrap().count
}

#[test]
fn a_behaviour_added_during_an_update_starts_with_the_next_one() {
    let (mut scene, _, later) = scene_with("add to later");
    scene.update(&frame()).unwrap();
    assert_eq!(ticks(&scene, later), 0);
    scene.update(&frame()).unwrap();
    assert_eq!(ticks(&scene, later), 1);
}

#[test]
fn a_behaviour_replaced_during_an_update_is_a_new_one() {
    let (mut scene, _, later) = scene_with("replace later");
    scene.add(later, Tick { count: 10 }).unwrap();
    scene.update(&frame()).unwrap();
    assert_eq!(
        ticks(&scene, later),
        0,
        "the new component waits for the next update"
    );
}

#[test]
fn an_object_that_disables_itself_runs_nothing_more() {
    let (mut scene, first, _) = scene_with("disable self");
    scene.add(first, Tick::default()).unwrap();
    scene.update(&frame()).unwrap();
    assert_eq!(ticks(&scene, first), 0);
}

#[test]
fn an_object_enabled_during_an_update_starts_with_the_next_one() {
    let (mut scene, _, later) = scene_with("enable later");
    scene.add(later, Tick::default()).unwrap();
    scene.set_enabled(later, false).unwrap();
    scene.update(&frame()).unwrap();
    assert_eq!(ticks(&scene, later), 0);
    scene.update(&frame()).unwrap();
    assert_eq!(ticks(&scene, later), 1);
}

#[test]
fn an_object_disabled_during_an_update_is_skipped_at_once() {
    let (mut scene, _, later) = scene_with("disable later");
    scene.add(later, Tick::default()).unwrap();
    scene.update(&frame()).unwrap();
    assert_eq!(ticks(&scene, later), 0);
}

#[test]
fn a_behaviour_cannot_start_an_update_inside_an_update() {
    let (mut scene, first, later) = scene_with("nested update");
    scene.add(later, Tick::default()).unwrap();
    scene.update(&frame()).unwrap();
    assert_eq!(scene.get::<Script>(first).unwrap().action, "refused");
    assert_eq!(ticks(&scene, later), 1);
}

#[test]
fn a_panicking_behaviour_keeps_its_component_and_the_scene_stays_usable() {
    let (mut scene, first, later) = scene_with("panic");
    scene.add(later, Tick::default()).unwrap();

    let caught = catch_unwind(AssertUnwindSafe(|| scene.update(&frame())));
    assert!(caught.is_err(), "the panic reaches the caller");
    assert_eq!(
        scene.get::<Script>(first).unwrap().action,
        "panicked",
        "the component is back, with what it changed before it failed"
    );
    assert_eq!(
        ticks(&scene, later),
        0,
        "the rest of that update did not run"
    );

    scene.update(&frame()).unwrap();
    assert_eq!(ticks(&scene, later), 1);
}
