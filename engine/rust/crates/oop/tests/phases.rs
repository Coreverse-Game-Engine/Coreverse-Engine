//! The phases of an update, the fixed steps and the priorities.

use std::num::NonZeroU32;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use object_system::{
    ComponentRegistrar, FrameContext, ObjectDesc, ObjectId, Scene, SceneError, SceneExt,
};
use oop::{Behaviour, OopScene, UpdateContext};
use reflection::Reflect;

/// The calls made, on an object of its own.
#[derive(Default, Reflect)]
#[reflect(name = "oop_phases::Log")]
struct Log {
    lines: Vec<String>,
}

fn write(cx: &mut UpdateContext<'_>, what: &str) {
    let me = cx.object();
    let line = format!("{what} {}", cx.scene().name(me).unwrap());
    let log = log_object(cx.scene());
    cx.scene().get_mut::<Log>(log).unwrap().lines.push(line);
}

fn log_object(scene: &OopScene) -> ObjectId {
    scene
        .objects()
        .into_iter()
        .find(|&object| scene.has::<Log>(object).unwrap())
        .unwrap()
}

/// Writes down every phase.
macro_rules! probe {
    ($type:ident, $tag:literal, $priority:expr) => {
        #[derive(Default, Reflect)]
        #[reflect(name = $tag)]
        struct $type {}

        impl Behaviour for $type {
            const PRIORITY: i32 = $priority;

            fn on_enable(&mut self, cx: &mut UpdateContext<'_>) {
                write(cx, concat!("enable ", stringify!($type)));
            }
            fn on_start(&mut self, cx: &mut UpdateContext<'_>) {
                write(cx, concat!("start ", stringify!($type)));
            }
            fn fixed_update(&mut self, cx: &mut UpdateContext<'_>) {
                write(cx, concat!("fixed ", stringify!($type)));
            }
            fn update(&mut self, cx: &mut UpdateContext<'_>) {
                write(cx, concat!("update ", stringify!($type)));
            }
            fn late_update(&mut self, cx: &mut UpdateContext<'_>) {
                write(cx, concat!("late ", stringify!($type)));
            }
        }
    };
}
probe!(Early, "oop_phases::Early", 10);
probe!(Normal, "oop_phases::Normal", 0);
probe!(Late, "oop_phases::Late", -10);

/// Remembers the times it is given.
#[derive(Default, Reflect)]
#[reflect(name = "oop_phases::Times")]
struct Times {
    fixed: Vec<f64>,
    fixed_delta: f32,
    delta: f32,
    late_delta: f32,
    panic_in_fixed: bool,
}

impl Behaviour for Times {
    fn fixed_update(&mut self, cx: &mut UpdateContext<'_>) {
        self.fixed.push(cx.frame().elapsed_seconds);
        self.fixed_delta = cx.frame().delta_seconds;
        assert!(!self.panic_in_fixed, "on purpose");
    }
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        self.delta = cx.frame().delta_seconds;
    }
    fn late_update(&mut self, cx: &mut UpdateContext<'_>) {
        self.late_delta = cx.frame().delta_seconds;
    }
}

fn scene() -> OopScene {
    let mut scene = OopScene::new();
    scene.register_component::<Log>().unwrap();
    scene.register_behaviour::<Early>().unwrap();
    scene.register_behaviour::<Normal>().unwrap();
    scene.register_behaviour::<Late>().unwrap();
    scene.register_behaviour::<Times>().unwrap();
    scene.set_fixed_timestep(Duration::from_millis(10)).unwrap();
    let log = scene.create_object(ObjectDesc::new("log")).unwrap();
    scene.add(log, Log::default()).unwrap();
    scene
}

fn object(scene: &mut OopScene, name: &str) -> ObjectId {
    scene.create_object(ObjectDesc::new(name)).unwrap()
}

fn lines(scene: &OopScene) -> Vec<String> {
    scene.get::<Log>(log_object(scene)).unwrap().lines.clone()
}

/// Two objects whose components were added from the lowest priority to the highest.
fn ordered_scene() -> OopScene {
    let mut scene = scene();
    for name in ["a", "b"] {
        let id = object(&mut scene, name);
        scene.add(id, Late {}).unwrap();
        scene.add(id, Normal {}).unwrap();
        scene.add(id, Early {}).unwrap();
    }
    scene
}

#[test]
fn every_phase_runs_by_priority_and_then_by_hierarchy() {
    let mut scene = ordered_scene();
    scene.update(&FrameContext::default().next(0.02)).unwrap();
    let mut expected = Vec::new();
    for phase in ["enable", "start", "fixed", "fixed", "update", "late"] {
        for behaviour in ["Early", "Normal", "Late"] {
            for object in ["a", "b"] {
                expected.push(format!("{phase} {behaviour} {object}"));
            }
        }
    }
    assert_eq!(lines(&scene), expected);
}

#[test]
fn the_same_input_gives_the_same_calls() {
    let run = || {
        let mut scene = ordered_scene();
        let mut frame = FrameContext::default();
        for delta in [0.004, 0.03, 0.0, 0.017, 0.2] {
            frame = frame.next(delta);
            scene.update(&frame).unwrap();
        }
        lines(&scene)
    };
    assert_eq!(run(), run());
}

#[test]
fn fixed_steps_follow_the_time_passed() {
    let mut scene = scene();
    let a = object(&mut scene, "a");
    scene.add(a, Times::default()).unwrap();
    let mut frame = FrameContext::default().next(0.004);
    scene.update(&frame).unwrap();
    assert!(scene.get::<Times>(a).unwrap().fixed.is_empty());
    assert!((scene.fixed_alpha() - 0.4).abs() < 1e-6);

    frame = frame.next(0.027);
    scene.update(&frame).unwrap();
    let times = scene.get::<Times>(a).unwrap();
    assert_eq!(times.fixed, [0.01, 0.02, 0.03]);
    assert_eq!(times.fixed_delta, 0.01);
    assert_eq!((times.delta, times.late_delta), (0.027, 0.027));

    scene.set_max_fixed_steps(NonZeroU32::new(2).unwrap());
    scene.update(&frame.next(1.0)).unwrap();
    assert_eq!(scene.get::<Times>(a).unwrap().fixed.len(), 5);
    assert!(matches!(
        scene.set_fixed_timestep(Duration::ZERO),
        Err(SceneError::Unsupported { .. })
    ));
}

#[test]
fn a_panic_in_a_fixed_step_ends_the_update() {
    let mut scene = scene();
    let a = object(&mut scene, "a");
    scene
        .add(
            a,
            Times {
                panic_in_fixed: true,
                ..Times::default()
            },
        )
        .unwrap();
    let frame = FrameContext::default().next(0.05);
    assert!(catch_unwind(AssertUnwindSafe(|| scene.update(&frame))).is_err());
    let times = scene.get::<Times>(a).unwrap();
    assert_eq!((times.fixed.len(), times.delta), (1, 0.0));
    scene.check_integrity().unwrap();
}

/// Changes another object in one phase.
#[derive(Default, Reflect)]
#[reflect(name = "oop_phases::Switch")]
struct Switch {}

impl Behaviour for Switch {
    const PRIORITY: i32 = 100;

    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        let target = cx
            .scene()
            .objects()
            .into_iter()
            .find(|&id| cx.scene().name(id).unwrap() == "target")
            .unwrap();
        cx.scene().set_enabled(target, false).unwrap();
    }
}

#[test]
fn what_is_disabled_in_one_phase_misses_the_later_ones() {
    let mut scene = scene();
    scene.register_behaviour::<Switch>().unwrap();
    let target = object(&mut scene, "target");
    scene.add(target, Normal {}).unwrap();
    let switch = object(&mut scene, "switch");
    scene.add(switch, Switch {}).unwrap();
    scene.update(&FrameContext::default().next(0.01)).unwrap();
    assert_eq!(
        lines(&scene),
        [
            "enable Normal target",
            "start Normal target",
            "fixed Normal target"
        ]
    );
}
