//! What is specific to the classic model: behaviours, and their rules while they run.

use math::Vec3;
use object_system::conformance::fixture_registry;
use object_system::data::{self, SceneData};
use object_system::reference::ReferenceScene;
use object_system::{
    ComponentRegistrar, FrameContext, ObjectDesc, ObjectUuid, Scene, SceneError, SceneExt,
    Transform,
};
use oop::{Behaviour, OopScene, UpdateContext};
use reflection::{Reflect, TypeRegistry};

fn fixed_uuid(n: u128) -> ObjectUuid {
    ObjectUuid::from_uuid(uuid::Uuid::from_u128(n))
}

/// The object that holds the [`Log`].
fn log_uuid() -> ObjectUuid {
    fixed_uuid(0xC0DE)
}

/// The object that [`Killer`] destroys.
fn victim_uuid() -> ObjectUuid {
    fixed_uuid(0xDEAD)
}

fn frame(delta: f32) -> FrameContext {
    FrameContext::default().next(delta)
}

/// Plain data: what the recorders write into.
#[derive(Default, Reflect)]
#[reflect(name = "oop_tests::Log")]
struct Log {
    lines: Vec<String>,
}

fn write_line(cx: &mut UpdateContext<'_>, line: &str) {
    let log = cx.scene().find_by_uuid(log_uuid()).expect("a log object");
    cx.scene()
        .get_mut::<Log>(log)
        .expect("a Log component")
        .lines
        .push(line.to_owned());
}

macro_rules! recorder {
    ($name:ident, $path:literal) => {
        #[derive(Default, Reflect)]
        #[reflect(name = $path)]
        struct $name {
            name: String,
        }
        impl Behaviour for $name {
            fn update(&mut self, cx: &mut UpdateContext<'_>) {
                write_line(cx, &self.name);
            }
        }
    };
}
recorder!(Recorder, "oop_tests::Recorder");
recorder!(SecondRecorder, "oop_tests::SecondRecorder");

#[derive(Default, Reflect)]
#[reflect(name = "oop_tests::Counter")]
struct Counter {
    ticks: u32,
    last_delta: f32,
}

impl Behaviour for Counter {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        self.ticks += 1;
        self.last_delta = cx.frame().delta_seconds;
    }
}

#[derive(Default, Reflect)]
#[reflect(name = "oop_tests::Mover")]
struct Mover {
    velocity: Vec3,
}

impl Behaviour for Mover {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        let delta = cx.frame().delta_seconds;
        let me = cx.object();
        if let Ok(transform) = cx.scene().get_mut::<Transform>(me) {
            transform.translation += self.velocity * delta;
        }
    }
}

#[derive(Default, Reflect)]
#[reflect(name = "oop_tests::Spawner")]
struct Spawner {
    spawned: u32,
}

impl Behaviour for Spawner {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        let child = cx
            .scene()
            .create_object(ObjectDesc::new("spawned"))
            .unwrap();
        cx.scene().add(child, Counter::default()).unwrap();
        self.spawned += 1;
    }
}

#[derive(Default, Reflect)]
#[reflect(name = "oop_tests::SelfDestruct")]
struct SelfDestruct;

impl Behaviour for SelfDestruct {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        let me = cx.object();
        cx.scene().destroy_object(me).unwrap();
    }
}

#[derive(Default, Reflect)]
#[reflect(name = "oop_tests::Killer")]
struct Killer;

impl Behaviour for Killer {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        if let Some(victim) = cx.scene().find_by_uuid(victim_uuid()) {
            cx.scene().destroy_object(victim).unwrap();
        }
    }
}

#[derive(Default, Reflect)]
#[reflect(name = "oop_tests::Remover")]
struct Remover;

impl Behaviour for Remover {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        let me = cx.object();
        cx.scene().remove::<Remover>(me).unwrap();
    }
}

#[derive(Default, Reflect)]
#[reflect(name = "oop_tests::Peek")]
struct Peek {
    refused: bool,
}

impl Behaviour for Peek {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        let me = cx.object();
        self.refused = matches!(
            cx.scene().get::<Peek>(me),
            Err(SceneError::ComponentBusy { .. })
        ) && cx.scene().has::<Peek>(me).unwrap();
    }
}

/// Registers every fixture of this file, as behaviours where they are behaviours.
fn register_all(scene: &mut OopScene) {
    object_system::conformance::register_fixtures(scene);
    scene.register_component::<Log>().unwrap();
    scene.register_behaviour::<Recorder>().unwrap();
    scene.register_behaviour::<SecondRecorder>().unwrap();
    scene.register_behaviour::<Counter>().unwrap();
    scene.register_behaviour::<Mover>().unwrap();
    scene.register_behaviour::<Spawner>().unwrap();
    scene.register_behaviour::<SelfDestruct>().unwrap();
    scene.register_behaviour::<Killer>().unwrap();
    scene.register_behaviour::<Remover>().unwrap();
    scene.register_behaviour::<Peek>().unwrap();
}

/// A scene with the fixtures registered and an object holding the log.
fn scene_with_log() -> OopScene {
    let mut scene = OopScene::new();
    register_all(&mut scene);
    let log = scene
        .create_object(ObjectDesc::new("log").with_uuid(log_uuid()))
        .unwrap();
    scene.add(log, Log::default()).unwrap();
    scene
}

fn lines(scene: &OopScene) -> Vec<String> {
    let log = scene.find_by_uuid(log_uuid()).unwrap();
    scene.get::<Log>(log).unwrap().lines.clone()
}

fn named(
    scene: &mut OopScene,
    name: &str,
    parent: Option<object_system::ObjectId>,
) -> object_system::ObjectId {
    let mut desc = ObjectDesc::new(name);
    desc.parent = parent;
    let id = scene.create_object(desc).unwrap();
    scene
        .add(
            id,
            Recorder {
                name: name.to_owned(),
            },
        )
        .unwrap();
    id
}

#[test]
fn behaviours_run_in_hierarchy_order_for_active_objects_only() {
    let mut scene = scene_with_log();
    let root = named(&mut scene, "root", None);
    let a = named(&mut scene, "a", Some(root));
    named(&mut scene, "a1", Some(a));
    let b = named(&mut scene, "b", Some(root));
    named(&mut scene, "b1", Some(b));
    named(&mut scene, "second root", None);
    scene.set_enabled(b, false).unwrap();

    scene.update(&frame(0.1)).unwrap();
    assert_eq!(lines(&scene), ["root", "a", "a1", "second root"]);

    scene.set_enabled(b, true).unwrap();
    scene.update(&frame(0.1)).unwrap();
    assert_eq!(
        lines(&scene)[4..],
        ["root", "a", "a1", "b", "b1", "second root"]
    );
}

#[test]
fn the_behaviours_of_one_object_run_in_the_order_they_were_added() {
    let mut scene = scene_with_log();
    let object = scene.create_object(ObjectDesc::new("x")).unwrap();
    scene
        .add(
            object,
            SecondRecorder {
                name: "second".into(),
            },
        )
        .unwrap();
    scene
        .add(
            object,
            Recorder {
                name: "first-added-later".into(),
            },
        )
        .unwrap();
    scene.update(&frame(0.0)).unwrap();
    assert_eq!(lines(&scene), ["second", "first-added-later"]);
}

#[test]
fn behaviours_get_the_frame_and_change_other_components_of_their_object() {
    let mut scene = scene_with_log();
    let object = scene.create_object(ObjectDesc::new("mover")).unwrap();
    scene.add(object, Transform::IDENTITY).unwrap();
    scene
        .add(
            object,
            Mover {
                velocity: Vec3::new(2.0, 4.0, 6.0),
            },
        )
        .unwrap();
    scene.add(object, Counter::default()).unwrap();

    let first = frame(0.5);
    scene.update(&first).unwrap();
    scene.update(&first.next(0.25)).unwrap();

    let moved = scene.get::<Transform>(object).unwrap().translation;
    assert!(
        moved.approx_eq_eps(Vec3::new(1.5, 3.0, 4.5), 1e-5),
        "{moved:?}"
    );
    let counter = scene.get::<Counter>(object).unwrap();
    assert_eq!((counter.ticks, counter.last_delta), (2, 0.25));
}

#[test]
fn a_component_that_is_not_a_behaviour_is_not_updated() {
    let mut scene = OopScene::new();
    scene.register_component::<Counter>().unwrap();
    let object = scene.create_object(ObjectDesc::new("o")).unwrap();
    scene.add(object, Counter::default()).unwrap();
    scene.update(&frame(1.0)).unwrap();
    assert_eq!(scene.get::<Counter>(object).unwrap().ticks, 0);

    // Registering it as a behaviour later turns it on; registering it again as a plain type does not turn it off.
    scene.register_behaviour::<Counter>().unwrap();
    scene.register_component::<Counter>().unwrap();
    scene.update(&frame(1.0)).unwrap();
    assert_eq!(scene.get::<Counter>(object).unwrap().ticks, 1);
}

#[test]
fn objects_made_during_an_update_start_with_the_next_one() {
    let mut scene = scene_with_log();
    let spawner = scene.create_object(ObjectDesc::new("spawner")).unwrap();
    scene.add(spawner, Spawner::default()).unwrap();

    scene.update(&frame(0.1)).unwrap();
    assert_eq!(
        scene.object_count(),
        3,
        "the log, the spawner and one new object"
    );
    let first = scene
        .objects()
        .into_iter()
        .find(|&o| scene.name(o).unwrap() == "spawned")
        .unwrap();
    assert_eq!(
        scene.get::<Counter>(first).unwrap().ticks,
        0,
        "not updated in the frame it was made"
    );

    scene.update(&frame(0.1)).unwrap();
    assert_eq!(scene.object_count(), 4);
    assert_eq!(scene.get::<Counter>(first).unwrap().ticks, 1);
    assert_eq!(scene.get::<Spawner>(spawner).unwrap().spawned, 2);
}

#[test]
fn a_behaviour_may_destroy_its_own_object() {
    let mut scene = scene_with_log();
    let doomed = scene.create_object(ObjectDesc::new("doomed")).unwrap();
    scene.add(doomed, SelfDestruct).unwrap();
    scene
        .add(
            doomed,
            Recorder {
                name: "doomed".into(),
            },
        )
        .unwrap();
    named(&mut scene, "survivor", None);

    scene.update(&frame(0.1)).unwrap();
    assert!(!scene.contains(doomed));
    assert_eq!(
        lines(&scene),
        ["survivor"],
        "the rest of the doomed object's behaviours did not run"
    );
    scene.update(&frame(0.1)).unwrap();
}

#[test]
fn a_behaviour_may_destroy_an_object_that_has_not_run_yet() {
    let mut scene = scene_with_log();
    let killer = scene.create_object(ObjectDesc::new("killer")).unwrap();
    scene.add(killer, Killer).unwrap();
    let victim = scene
        .create_object(ObjectDesc::new("victim").with_uuid(victim_uuid()))
        .unwrap();
    scene
        .add(
            victim,
            Recorder {
                name: "victim".into(),
            },
        )
        .unwrap();
    named(&mut scene, "bystander", None);

    scene.update(&frame(0.1)).unwrap();
    assert!(!scene.contains(victim));
    assert_eq!(lines(&scene), ["bystander"]);
}

#[test]
fn a_behaviour_may_remove_its_own_component() {
    let mut scene = scene_with_log();
    let object = scene.create_object(ObjectDesc::new("o")).unwrap();
    scene.add(object, Remover).unwrap();
    scene.update(&frame(0.1)).unwrap();
    assert!(!scene.has::<Remover>(object).unwrap());
    scene.update(&frame(0.1)).unwrap();
}

#[test]
fn a_behaviour_reaches_itself_only_through_self_and_gets_the_component_back() {
    let mut scene = scene_with_log();
    let object = scene.create_object(ObjectDesc::new("o")).unwrap();
    scene.add(object, Peek::default()).unwrap();
    scene.update(&frame(0.1)).unwrap();
    let peek = scene
        .get::<Peek>(object)
        .expect("readable again after the update");
    assert!(
        peek.refused,
        "the scene refused the running component but still listed it"
    );
}

/// The component types of the fixtures above, for the type registry of the scene data functions.
fn registry() -> TypeRegistry {
    let mut registry = fixture_registry();
    registry.register::<Log>().unwrap();
    registry.register::<Recorder>().unwrap();
    registry.register::<Counter>().unwrap();
    registry.register::<Mover>().unwrap();
    registry
}

/// `data` with the components of every object in the order of their type paths.
fn by_path(data: &SceneData) -> SceneData {
    let mut data = data.clone();
    for object in &mut data.objects {
        object
            .components
            .sort_by(|a, b| a.type_path.cmp(&b.type_path));
    }
    data
}

#[test]
fn a_scene_moves_to_the_other_model_and_back_with_its_behaviours() {
    let registry = registry();
    let mut original = scene_with_log();
    let root = named(&mut original, "root", None);
    original
        .add(root, Transform::from_translation(Vec3::new(1.0, 2.0, 3.0)))
        .unwrap();
    original
        .add(
            root,
            Counter {
                ticks: 7,
                last_delta: 0.5,
            },
        )
        .unwrap();
    named(&mut original, "child", Some(root));
    let data = data::capture(&original, &registry).unwrap();
    assert_eq!(data.model, object_system::ObjectModel::Oop);

    // To the reference scene, which stands for the other model: it has no behaviours, only data.
    let mut other = ReferenceScene::new();
    object_system::conformance::register_fixtures(&mut other);
    other.register_component::<Log>().unwrap();
    other.register_component::<Recorder>().unwrap();
    other.register_component::<Counter>().unwrap();
    other.register_component::<Mover>().unwrap();
    data::apply(&mut other, &data, &registry).unwrap();
    let there = data::capture(&other, &registry).unwrap();
    // The other model keeps no order of components, so the data lists them by type path.
    assert_eq!(
        there.objects,
        by_path(&data).objects,
        "the same objects, the same components"
    );

    // And back: a fresh classic scene, whose behaviours start running again.
    let mut back = OopScene::new();
    register_all(&mut back);
    data::apply(&mut back, &there, &registry).unwrap();
    assert_eq!(
        by_path(&data::capture(&back, &registry).unwrap()).objects,
        by_path(&data).objects
    );
    back.update(&frame(0.1)).unwrap();
    let root_again = back.find_by_uuid(original.uuid(root).unwrap()).unwrap();
    assert_eq!(back.get::<Counter>(root_again).unwrap().ticks, 8);
}

#[test]
fn the_host_registers_on_the_concrete_scene_and_then_boxes_it() {
    let registry = registry();
    let mut source = scene_with_log();
    named(&mut source, "only", None);
    let data = data::capture(&source, &registry).unwrap();

    // `register_*` is generic, so it cannot be called through `dyn Scene`; the host does it before boxing.
    let mut concrete = OopScene::new();
    register_all(&mut concrete);
    let mut boxed: Box<dyn Scene> = Box::new(concrete);
    data::apply(&mut *boxed, &data, &registry).unwrap();
    boxed.update(&frame(0.1)).unwrap();
    assert_eq!(boxed.object_count(), 2);
    let log = boxed.find_by_uuid(log_uuid()).unwrap();
    let log_key = <Log as reflection::Typed>::static_type_info().key();
    let reflected = boxed.component(log, log_key).unwrap();
    assert_eq!(reflected.downcast_ref::<Log>().unwrap().lines, ["only"]);
}
