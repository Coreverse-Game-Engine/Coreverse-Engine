//! The life of a behaviour: what is called, when, and in which order; and deferred commands.

use std::panic::{AssertUnwindSafe, catch_unwind};

use object_system::{
    ComponentRegistrar, FrameContext, ObjectDesc, ObjectId, Scene, SceneError, SceneExt,
};
use oop::{Behaviour, CommandError, OopScene, UpdateContext};
use reflection::Reflect;

/// The calls made, on an object of its own.
#[derive(Default, Reflect)]
#[reflect(name = "oop_life::Log")]
struct Log {
    lines: Vec<String>,
}

fn log_object(scene: &OopScene) -> ObjectId {
    scene
        .objects()
        .into_iter()
        .find(|&object| scene.has::<Log>(object).unwrap())
        .unwrap()
}

fn named(scene: &OopScene, name: &str) -> Option<ObjectId> {
    scene
        .objects()
        .into_iter()
        .find(|&object| scene.name(object).unwrap() == name)
}

/// Writes down every call, and does `action` in the method named `when`.
macro_rules! probe {
    ($type:ident, $tag:literal) => {
        #[derive(Default, Reflect)]
        #[reflect(name = $tag)]
        struct $type {
            when: String,
            action: String,
        }

        impl Behaviour for $type {
            fn on_enable(&mut self, cx: &mut UpdateContext<'_>) {
                call(cx, stringify!($type), "enable", &self.when, &self.action);
            }
            fn on_start(&mut self, cx: &mut UpdateContext<'_>) {
                call(cx, stringify!($type), "start", &self.when, &self.action);
            }
            fn update(&mut self, cx: &mut UpdateContext<'_>) {
                call(cx, stringify!($type), "update", &self.when, &self.action);
            }
            fn on_disable(&mut self, cx: &mut UpdateContext<'_>) {
                call(cx, stringify!($type), "disable", &self.when, &self.action);
            }
            fn on_destroy(&mut self, cx: &mut UpdateContext<'_>) {
                call(cx, stringify!($type), "destroy", &self.when, &self.action);
            }
        }
    };
}
probe!(A, "oop_life::A");
probe!(B, "oop_life::B");

fn call(cx: &mut UpdateContext<'_>, probe: &str, method: &str, when: &str, action: &str) {
    let me = cx.object();
    // Fails the test if a method is ever called for an object that is gone.
    let name = cx.scene().name(me).unwrap().to_owned();
    let log = log_object(cx.scene());
    cx.scene()
        .get_mut::<Log>(log)
        .unwrap()
        .lines
        .push(format!("{method} {name}.{probe}"));
    if when != method {
        return;
    }
    match action {
        "destroy self" => cx.scene().destroy_object(me).unwrap(),
        "remove self" => cx.scene().remove::<A>(me).map(drop).unwrap(),
        "remove self, destroy self" => {
            cx.scene().remove::<A>(me).unwrap();
            cx.scene().destroy_object(me).unwrap();
        }
        "disable self" => cx.scene().set_enabled(me, false).unwrap(),
        "panic" => panic!("on purpose"),
        "change own structure" => {
            let scene = cx.scene();
            let refused = |result: Result<(), SceneError>| {
                assert!(matches!(result, Err(SceneError::Unsupported { .. })));
            };
            refused(scene.add(me, B::default()));
            refused(
                scene
                    .create_object(ObjectDesc::new("x").with_parent(me))
                    .map(drop),
            );
            let other = scene.create_object(ObjectDesc::new("other")).unwrap();
            refused(scene.set_parent(me, Some(other)));
            refused(scene.set_parent(other, Some(me)));
        }
        "spawn" => {
            let commands = &mut cx.commands();
            let uuid = commands.spawn(ObjectDesc::new("spawned"));
            commands.add(uuid, A::default());
        }
        "spawn, panic" => {
            cx.commands().spawn(ObjectDesc::new("spawned"));
            panic!("on purpose");
        }
        "destroy target twice, add to it" => {
            if let Some(target) = named(cx.scene(), "target") {
                let mut commands = cx.commands();
                commands.destroy(target);
                commands.destroy(target);
                commands.add(target, B::default());
            }
        }
        _ => {}
    }
}

fn scene() -> OopScene {
    let mut scene = OopScene::new();
    scene.register_component::<Log>().unwrap();
    scene.register_behaviour::<A>().unwrap();
    scene.register_behaviour::<B>().unwrap();
    let log = scene.create_object(ObjectDesc::new("log")).unwrap();
    scene.add(log, Log::default()).unwrap();
    scene
}

fn object(scene: &mut OopScene, name: &str) -> ObjectId {
    scene.create_object(ObjectDesc::new(name)).unwrap()
}

fn doing(when: &str, action: &str) -> A {
    A {
        when: when.into(),
        action: action.into(),
    }
}

fn update(scene: &mut OopScene) {
    scene.update(&FrameContext::default().next(0.1)).unwrap();
    scene.check_integrity().unwrap();
}

/// The lines written since the last call.
fn take(scene: &mut OopScene) -> Vec<String> {
    let log = log_object(scene);
    std::mem::take(&mut scene.get_mut::<Log>(log).unwrap().lines)
}

#[test]
fn everything_is_enabled_then_started_then_updated() {
    let mut scene = scene();
    let parent = object(&mut scene, "p");
    scene.add(parent, A::default()).unwrap();
    let child = scene
        .create_object(ObjectDesc::new("c").with_parent(parent))
        .unwrap();
    scene.add(child, A::default()).unwrap();
    update(&mut scene);
    assert_eq!(
        take(&mut scene),
        [
            "enable p.A",
            "enable c.A",
            "start p.A",
            "start c.A",
            "update p.A",
            "update c.A"
        ]
    );
    update(&mut scene);
    assert_eq!(take(&mut scene), ["update p.A", "update c.A"]);
}

#[test]
fn a_scene_that_is_only_edited_calls_nothing() {
    let mut scene = scene();
    let a = object(&mut scene, "a");
    scene.add(a, A::default()).unwrap();
    scene.set_enabled(a, false).unwrap();
    scene.set_enabled(a, true).unwrap();
    scene.remove::<A>(a).unwrap();
    scene.add(a, A::default()).unwrap();
    scene.destroy_object(a).unwrap();
    assert!(take(&mut scene).is_empty());
}

#[test]
fn disabling_is_told_at_once_and_enabling_at_the_next_update() {
    let mut scene = scene();
    let parent = object(&mut scene, "p");
    let child = scene
        .create_object(ObjectDesc::new("c").with_parent(parent))
        .unwrap();
    scene.add(child, A::default()).unwrap();
    update(&mut scene);
    take(&mut scene);

    scene.set_enabled(parent, false).unwrap();
    assert_eq!(take(&mut scene), ["disable c.A"]);
    scene.set_enabled(parent, true).unwrap();
    assert!(take(&mut scene).is_empty());
    update(&mut scene);
    assert_eq!(take(&mut scene), ["enable c.A", "update c.A"]);

    // Moving below a disabled object disables too.
    let off = scene
        .create_object(ObjectDesc::new("off").disabled())
        .unwrap();
    scene.set_parent(child, Some(off)).unwrap();
    assert_eq!(take(&mut scene), ["disable c.A"]);
}

#[test]
fn destroying_ends_lives_children_first_and_last_added_first() {
    let mut scene = scene();
    let parent = object(&mut scene, "p");
    scene.add(parent, A::default()).unwrap();
    scene.add(parent, B::default()).unwrap();
    let child = scene
        .create_object(ObjectDesc::new("c").with_parent(parent))
        .unwrap();
    scene.add(child, A::default()).unwrap();
    update(&mut scene);
    take(&mut scene);

    scene.destroy_object(parent).unwrap();
    assert_eq!(
        take(&mut scene),
        [
            "disable c.A",
            "destroy c.A",
            "disable p.B",
            "destroy p.B",
            "disable p.A",
            "destroy p.A"
        ]
    );
    scene.check_integrity().unwrap();
}

#[test]
fn removing_ends_a_life_and_a_disabled_behaviour_is_still_destroyed() {
    let mut scene = scene();
    let a = object(&mut scene, "a");
    scene.add(a, A::default()).unwrap();
    scene.add(a, B::default()).unwrap();
    update(&mut scene);
    take(&mut scene);
    scene.remove::<A>(a).unwrap();
    assert_eq!(take(&mut scene), ["disable a.A", "destroy a.A"]);
    scene.set_enabled(a, false).unwrap();
    take(&mut scene);
    scene.destroy_object(a).unwrap();
    assert_eq!(take(&mut scene), ["destroy a.B"]);
}

#[test]
fn a_behaviour_that_ends_itself_is_told_after_its_method_returns() {
    for (action, expected, alive) in [
        (
            "destroy self",
            &["disable a.B", "destroy a.B", "disable a.A", "destroy a.A"][..],
            false,
        ),
        (
            "remove self",
            &["disable a.A", "destroy a.A", "update a.B"][..],
            true,
        ),
        (
            "remove self, destroy self",
            &["disable a.A", "destroy a.A", "disable a.B", "destroy a.B"][..],
            false,
        ),
    ] {
        let mut scene = scene();
        let a = object(&mut scene, "a");
        scene.add(a, doing("update", action)).unwrap();
        scene.add(a, B::default()).unwrap();
        update(&mut scene);
        let lines = take(&mut scene);
        // Two enables, two starts and the update that ends it come first.
        assert_eq!(&lines[5..], expected, "{action}");
        assert_eq!(scene.contains(a), alive, "{action}");
    }
}

#[test]
fn a_behaviour_that_disables_itself_is_told_after_its_method_returns() {
    let mut scene = scene();
    let a = object(&mut scene, "a");
    scene.add(a, doing("enable", "disable self")).unwrap();
    update(&mut scene);
    assert_eq!(take(&mut scene), ["enable a.A", "disable a.A"]);
}

#[test]
fn an_object_being_destroyed_cannot_be_rebuilt() {
    let mut scene = scene();
    let a = object(&mut scene, "a");
    scene
        .add(a, doing("destroy", "change own structure"))
        .unwrap();
    update(&mut scene);
    scene.destroy_object(a).unwrap();
    assert!(!scene.contains(a));
    scene.check_integrity().unwrap();
}

#[test]
fn a_panic_in_on_destroy_does_not_stop_the_destroy() {
    let mut scene = scene();
    let a = object(&mut scene, "a");
    scene.add(a, B::default()).unwrap();
    scene.add(a, doing("destroy", "panic")).unwrap();
    update(&mut scene);
    take(&mut scene);
    let caught = catch_unwind(AssertUnwindSafe(|| scene.destroy_object(a)));
    assert!(caught.is_err());
    assert!(!scene.contains(a));
    assert_eq!(
        take(&mut scene),
        ["disable a.A", "destroy a.A", "disable a.B", "destroy a.B"]
    );
    scene.check_integrity().unwrap();
    update(&mut scene);
}

#[test]
fn commands_are_applied_after_every_behaviour_has_run() {
    let mut scene = scene();
    let a = object(&mut scene, "a");
    scene.add(a, doing("update", "spawn")).unwrap();
    let b = object(&mut scene, "b");
    scene.add(b, B::default()).unwrap();
    update(&mut scene);
    let spawned = named(&scene, "spawned").unwrap();
    assert!(scene.has::<A>(spawned).unwrap());
    assert!(
        !take(&mut scene).iter().any(|line| line.contains("spawned")),
        "it starts with the next update"
    );
    assert!(scene.take_command_errors().is_empty());
}

#[test]
fn a_refused_command_is_reported_and_the_rest_go_on() {
    let mut scene = scene();
    let a = object(&mut scene, "a");
    scene
        .add(a, doing("update", "destroy target twice, add to it"))
        .unwrap();
    let target = object(&mut scene, "target");
    update(&mut scene);
    assert!(!scene.contains(target));
    assert!(matches!(
        scene.take_command_errors()[..],
        [CommandError::Scene(SceneError::UnknownObject { .. })]
    ));
}

#[test]
fn commands_of_an_on_destroy_are_applied_before_destroy_returns() {
    let mut scene = scene();
    let a = object(&mut scene, "a");
    scene.add(a, doing("destroy", "spawn")).unwrap();
    update(&mut scene);
    scene.destroy_object(a).unwrap();
    assert!(named(&scene, "spawned").is_some());
}

#[test]
fn a_panic_drops_the_commands() {
    let mut scene = scene();
    let a = object(&mut scene, "a");
    scene.add(a, doing("update", "spawn, panic")).unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| update(&mut scene))).is_err());
    assert!(named(&scene, "spawned").is_none());
    scene.check_integrity().unwrap();
}

/// On the way out, destroys or disables the next object of a chain.
#[derive(Default, Reflect)]
#[reflect(name = "oop_life::Domino")]
struct Domino {
    next: object_system::ObjectRef,
    destroy: bool,
}

impl Behaviour for Domino {
    fn update(&mut self, _: &mut UpdateContext<'_>) {}

    fn on_disable(&mut self, cx: &mut UpdateContext<'_>) {
        if !self.destroy
            && let Some(next) = self.next.resolve(cx.scene())
        {
            cx.scene().set_enabled(next, false).unwrap();
        }
    }

    fn on_destroy(&mut self, cx: &mut UpdateContext<'_>) {
        if self.destroy
            && let Some(next) = self.next.resolve(cx.scene())
        {
            cx.scene().destroy_object(next).unwrap();
        }
    }
}

#[test]
fn a_long_chain_does_not_overflow_the_stack() {
    let length = if cfg!(miri) { 100 } else { 3_000 };
    for destroy in [true, false] {
        let mut scene = OopScene::new();
        scene.register_behaviour::<Domino>().unwrap();
        let chain: Vec<ObjectId> = (0..length).map(|_| object(&mut scene, "d")).collect();
        for (index, &id) in chain.iter().enumerate() {
            let next = chain.get(index + 1).map_or_else(Default::default, |&next| {
                object_system::ObjectRef::to(&scene, next).unwrap()
            });
            scene.add(id, Domino { next, destroy }).unwrap();
        }
        update(&mut scene);
        if destroy {
            scene.destroy_object(chain[0]).unwrap();
            assert_eq!(scene.object_count(), 0);
        } else {
            scene.set_enabled(chain[0], false).unwrap();
            assert!(chain.iter().all(|&id| !scene.is_enabled(id).unwrap()));
        }
        scene.check_integrity().unwrap();
    }
}
