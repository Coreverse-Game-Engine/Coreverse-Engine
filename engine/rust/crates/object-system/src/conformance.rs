//! The tests every object model has to pass.
//!
//! The rules of the [`Scene`] contract are written on the trait; this module checks them against a real
//! implementation. A model runs the whole suite with one line in its own tests:
//!
//! ```ignore
//! object_system::conformance::run_all(|| MyScene::new());
//! ```
//!
//! The factory makes a fresh, empty scene each time it is called. The scene has to be a [`ComponentRegistrar`]
//! as well: the suite registers [`Transform`] and its own fixture components ([`Health`], [`Label`],
//! [`Marker`], [`Scratch`], [`Link`]) before using them. Every check is also public, so a model can run one at a time.
//! A failed check panics with a message that names the rule.
//!
//! Available with the `testing` feature.

use std::sync::{Arc, Mutex};

use event::EventBus;
use math::{Quat, Vec3};
use reflection::{Reflect, TypeKey, TypeRegistry, Typed};

use crate::data::{self, ComponentData, SceneData, SceneDataError};
use crate::error::SceneError;
use crate::events::{
    ComponentAdded, ComponentRemoved, ObjectCreated, ObjectDestroyed, ObjectEnabledChanged,
    ObjectRenamed, ObjectReparented,
};
use crate::frame::FrameContext;
use crate::id::{ObjectId, ObjectUuid};
use crate::object_ref::ObjectRef;
use crate::scene::{ComponentRegistrar, ObjectDesc, Scene, SceneExt, register_standard_components};
use crate::transform::Transform;

/// A fixture component: two numbers.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "object_system::conformance::Health")]
pub struct Health {
    /// The current value.
    pub current: i32,
    /// The largest value.
    pub max: i32,
}

/// A fixture component: a tuple struct with a text.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "object_system::conformance::Label")]
pub struct Label(pub String);

/// A fixture component without data.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "object_system::conformance::Marker")]
pub struct Marker;

/// A fixture component that is `transient`: a saved scene does not contain it.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "object_system::conformance::Scratch", transient)]
pub struct Scratch {
    /// Anything.
    pub value: u32,
}

/// A fixture component that refers to another object.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "object_system::conformance::Link")]
pub struct Link {
    /// The object referred to.
    pub target: ObjectRef,
}

/// A fixture type that is **not** registered in the scene by the suite, to check what an unknown type does.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "object_system::conformance::Unregistered")]
pub struct Unregistered {
    /// Anything.
    pub value: u32,
}

/// Registers [`Transform`] and the fixture components in a scene.
///
/// # Panics
///
/// If the scene refuses one of them.
pub fn register_fixtures<R: ComponentRegistrar + ?Sized>(registrar: &mut R) {
    register_standard_components(registrar).expect("a scene must accept `Transform`");
    registrar
        .register_component::<Health>()
        .expect("a scene must accept a plain struct component");
    registrar
        .register_component::<Label>()
        .expect("a scene must accept a tuple struct component");
    registrar
        .register_component::<Marker>()
        .expect("a scene must accept a unit struct component");
    registrar
        .register_component::<Scratch>()
        .expect("a scene must accept a transient component");
    registrar
        .register_component::<Link>()
        .expect("a scene must accept a component with an object reference");
}

/// A type registry with [`Transform`] and the fixture components, for the scene data checks.
///
/// # Panics
///
/// If registering fails, which would be a bug of the suite.
#[must_use]
pub fn fixture_registry() -> TypeRegistry {
    let mut registry = TypeRegistry::new();
    registry.register::<Transform>().expect("Transform");
    registry.register::<Health>().expect("Health");
    registry.register::<Label>().expect("Label");
    registry.register::<Marker>().expect("Marker");
    registry.register::<Scratch>().expect("Scratch");
    registry.register::<Link>().expect("Link");
    registry
}

fn fresh<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) -> S {
    let mut scene = make();
    register_fixtures(&mut scene);
    assert_eq!(
        scene.object_count(),
        0,
        "the factory must make an empty scene"
    );
    scene
}

fn key<T: Typed>() -> TypeKey {
    T::static_type_info().key()
}

fn sorted(mut ids: Vec<ObjectId>) -> Vec<ObjectId> {
    ids.sort();
    ids
}

/// Runs every check of the suite.
///
/// # Panics
///
/// On the first rule the scene breaks.
pub fn run_all<S: Scene + ComponentRegistrar>(make: impl Fn() -> S) {
    object_lifecycle(&make);
    names_and_flags(&make);
    uuids(&make);
    hierarchy(&make);
    destroying_subtrees(&make);
    components(&make);
    registration(&make);
    events(&make);
    update(&make);
    scene_data_round_trip(&make);
    scene_data_apply_is_atomic(&make);
    scene_data_accepts_any_order(&make);
    deep_hierarchy(&make);
    object_references(&make);
}

/// Objects are created and destroyed, ids go stale, slots are reused with another generation.
pub fn object_lifecycle<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    let mut scene = fresh(make);
    let a = scene.create_object(ObjectDesc::new("a")).unwrap();
    let b = scene.create_object(ObjectDesc::new("b")).unwrap();
    assert_eq!(scene.object_count(), 2);
    assert!(scene.contains(a) && scene.contains(b));
    assert_eq!(
        sorted(scene.objects()),
        sorted(vec![a, b]),
        "objects() lists every live object"
    );

    scene.destroy_object(a).unwrap();
    assert!(!scene.contains(a), "a destroyed object is gone");
    assert_eq!(scene.object_count(), 1);
    for result in [
        scene.name(a).map(|_| ()),
        scene.destroy_object(a),
        scene.set_name(a, "x"),
        scene.is_enabled(a).map(|_| ()),
    ] {
        assert_eq!(result, Err(SceneError::UnknownObject { object: a }));
    }

    let c = scene.create_object(ObjectDesc::new("c")).unwrap();
    assert_ne!(c, a, "a reused slot must get another generation");
    assert!(!scene.contains(a), "an old id must not name the new object");
    assert!(scene.contains(c));
    assert_eq!(scene.name(c).unwrap(), "c");
}

/// Names and the enabled flag, and how the flag of an ancestor changes `is_active`.
pub fn names_and_flags<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    let mut scene = fresh(make);
    let root = scene.create_object(ObjectDesc::new("root")).unwrap();
    let child = scene
        .create_object(ObjectDesc::new("child").with_parent(root))
        .unwrap();
    let off = scene
        .create_object(ObjectDesc::new("off").disabled())
        .unwrap();
    assert_eq!(scene.name(root).unwrap(), "root");
    scene.set_name(root, "renamed").unwrap();
    scene.set_name(root, "renamed").unwrap();
    assert_eq!(scene.name(root).unwrap(), "renamed");
    scene.set_name(root, "").unwrap();
    assert_eq!(scene.name(root).unwrap(), "", "an empty name is allowed");

    assert!(scene.is_enabled(root).unwrap(), "objects start enabled");
    assert!(
        !scene.is_enabled(off).unwrap(),
        "`disabled()` starts switched off"
    );
    assert!(!scene.is_active(off).unwrap());

    assert!(scene.is_active(child).unwrap());
    scene.set_enabled(root, false).unwrap();
    assert!(
        scene.is_enabled(child).unwrap(),
        "the flag is the object's own"
    );
    assert!(
        !scene.is_active(child).unwrap(),
        "an object under a disabled ancestor is not active"
    );
    scene.set_enabled(root, true).unwrap();
    assert!(scene.is_active(child).unwrap());
}

/// Persistent ids: unique, findable, caller-supplied, never nil.
pub fn uuids<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    let mut scene = fresh(make);
    let a = scene.create_object(ObjectDesc::new("a")).unwrap();
    let b = scene.create_object(ObjectDesc::new("b")).unwrap();
    let (ua, ub) = (scene.uuid(a).unwrap(), scene.uuid(b).unwrap());
    assert_ne!(ua, ub);
    assert_ne!(ua, ObjectUuid::nil(), "a made-up uuid is never nil");
    assert_eq!(scene.find_by_uuid(ua), Some(a));
    assert_eq!(scene.find_by_uuid(ObjectUuid::new()), None);

    let given = ObjectUuid::new();
    let c = scene
        .create_object(ObjectDesc::new("c").with_uuid(given))
        .unwrap();
    assert_eq!(scene.uuid(c).unwrap(), given, "a given uuid is used");

    assert_eq!(
        scene.create_object(ObjectDesc::new("again").with_uuid(given)),
        Err(SceneError::DuplicateUuid { uuid: given })
    );
    assert_eq!(
        scene.create_object(ObjectDesc::new("nil").with_uuid(ObjectUuid::nil())),
        Err(SceneError::NilUuid)
    );
    assert_eq!(
        scene.object_count(),
        3,
        "a refused creation changes nothing"
    );

    scene.destroy_object(c).unwrap();
    assert_eq!(
        scene.find_by_uuid(given),
        None,
        "a destroyed object's uuid is free"
    );
    let d = scene
        .create_object(ObjectDesc::new("d").with_uuid(given))
        .unwrap();
    assert_eq!(scene.find_by_uuid(given), Some(d));
}

/// Parents, children, their order, moving, and the refused loops.
pub fn hierarchy<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    let mut scene = fresh(make);
    let root = scene.create_object(ObjectDesc::new("root")).unwrap();
    let other = scene.create_object(ObjectDesc::new("other")).unwrap();
    let [a, b, c] = ["a", "b", "c"].map(|name| {
        scene
            .create_object(ObjectDesc::new(name).with_parent(root))
            .unwrap()
    });
    assert_eq!(
        scene.roots(),
        vec![root, other],
        "roots keep their creation order"
    );
    assert_eq!(scene.children(root).unwrap(), vec![a, b, c]);
    assert_eq!(scene.parent(a).unwrap(), Some(root));
    assert_eq!(scene.parent(root).unwrap(), None);
    assert_eq!(scene.children(a).unwrap(), vec![]);

    scene.set_parent(b, None).unwrap();
    assert_eq!(
        scene.roots(),
        vec![root, other, b],
        "a moved object goes last"
    );
    assert_eq!(scene.children(root).unwrap(), vec![a, c]);
    scene.set_parent(a, Some(other)).unwrap();
    scene.set_parent(c, Some(other)).unwrap();
    assert_eq!(scene.children(other).unwrap(), vec![a, c]);
    assert!(scene.children(root).unwrap().is_empty());

    // Setting the same parent changes nothing, not even the order.
    scene.set_parent(a, Some(other)).unwrap();
    assert_eq!(scene.children(other).unwrap(), vec![a, c]);
    scene.set_parent(other, None).unwrap();
    assert_eq!(scene.roots(), vec![root, other, b]);

    // Loops and unknown ids are refused and change nothing.
    scene.set_parent(a, Some(c)).unwrap();
    assert_eq!(
        scene.set_parent(other, Some(a)),
        Err(SceneError::HierarchyCycle {
            object: other,
            parent: a
        }),
        "an object cannot go below its own descendant"
    );
    assert_eq!(
        scene.set_parent(a, Some(a)),
        Err(SceneError::HierarchyCycle {
            object: a,
            parent: a
        })
    );
    let gone = scene.create_object(ObjectDesc::new("gone")).unwrap();
    scene.destroy_object(gone).unwrap();
    assert_eq!(
        scene.set_parent(a, Some(gone)),
        Err(SceneError::UnknownObject { object: gone })
    );
    assert_eq!(
        scene.create_object(ObjectDesc::new("orphan").with_parent(gone)),
        Err(SceneError::UnknownObject { object: gone })
    );
    assert_eq!(scene.parent(a).unwrap(), Some(c));
    assert_eq!(scene.parent(other).unwrap(), None);
    assert_eq!(scene.object_count(), 5);
}

/// Destroying an object destroys everything below it.
pub fn destroying_subtrees<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    let mut scene = fresh(make);
    let root = scene.create_object(ObjectDesc::new("root")).unwrap();
    let a = scene
        .create_object(ObjectDesc::new("a").with_parent(root))
        .unwrap();
    let aa = scene
        .create_object(ObjectDesc::new("aa").with_parent(a))
        .unwrap();
    let b = scene
        .create_object(ObjectDesc::new("b").with_parent(root))
        .unwrap();
    let uuid_aa = scene.uuid(aa).unwrap();

    scene.destroy_object(a).unwrap();
    assert!(
        !scene.contains(a) && !scene.contains(aa),
        "descendants go with it"
    );
    assert_eq!(scene.find_by_uuid(uuid_aa), None);
    assert_eq!(
        scene.children(root).unwrap(),
        vec![b],
        "the parent forgets it"
    );
    assert_eq!(scene.object_count(), 2);

    scene.destroy_object(root).unwrap();
    assert!(scene.roots().is_empty());
    assert_eq!(scene.object_count(), 0);
    assert!(!scene.contains(b));
}

/// Components: add, read, change, remove, and everything that is refused.
pub fn components<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    let mut scene = fresh(make);
    let object = scene.create_object(ObjectDesc::new("o")).unwrap();
    assert!(scene.component_types(object).unwrap().is_empty());
    assert!(!scene.has::<Health>(object).unwrap());

    scene
        .add(
            object,
            Health {
                current: 5,
                max: 10,
            },
        )
        .unwrap();
    assert!(scene.has::<Health>(object).unwrap());
    assert_eq!(
        scene.get::<Health>(object).unwrap(),
        &Health {
            current: 5,
            max: 10
        }
    );
    scene.get_mut::<Health>(object).unwrap().current = 7;
    assert_eq!(scene.get::<Health>(object).unwrap().current, 7);

    // Through reflection, the way an inspector does it.
    let reflected = scene.component_mut(object, key::<Health>()).unwrap();
    reflected
        .downcast_mut::<Health>()
        .expect("the stored value is a Health")
        .max = 20;
    assert_eq!(scene.get::<Health>(object).unwrap().max, 20);

    scene.add(object, Label("hello".into())).unwrap();
    scene.add(object, Marker).unwrap();
    let mut types = scene.component_types(object).unwrap();
    types.sort_by_key(|type_key| type_key.path());
    let mut expected = vec![key::<Health>(), key::<Label>(), key::<Marker>()];
    expected.sort_by_key(|type_key| type_key.path());
    assert_eq!(types, expected, "each component type is listed once");

    assert_eq!(
        scene.add(object, Health { current: 1, max: 1 }),
        Err(SceneError::ComponentExists {
            object,
            type_path: key::<Health>().path().to_owned()
        }),
        "an object has at most one component of a type"
    );
    assert_eq!(
        scene.get::<Health>(object).unwrap().current,
        7,
        "a refused add changes nothing"
    );

    assert_eq!(
        scene.add(object, Unregistered { value: 1 }),
        Err(SceneError::ComponentNotRegistered {
            type_path: key::<Unregistered>().path().to_owned()
        })
    );
    assert!(matches!(
        scene.get::<Scratch>(object),
        Err(SceneError::ComponentMissing { .. })
    ));
    assert!(!scene.has::<Unregistered>(object).unwrap());

    // A dynamic value of the right shape is built into the real component (what a loaded file gives).
    let second = scene.create_object(ObjectDesc::new("p")).unwrap();
    let dynamic = Health { current: 3, max: 4 }.clone_value().unwrap();
    assert!(!dynamic.is::<Health>(), "the clone is a dynamic value");
    scene.add_component(second, dynamic).unwrap();
    assert_eq!(
        scene.get::<Health>(second).unwrap(),
        &Health { current: 3, max: 4 }
    );

    scene.remove::<Marker>(object).unwrap();
    assert!(!scene.has::<Marker>(object).unwrap());
    assert!(matches!(
        scene.remove::<Marker>(object),
        Err(SceneError::ComponentMissing { .. })
    ));

    let stale = scene.create_object(ObjectDesc::new("stale")).unwrap();
    scene.destroy_object(stale).unwrap();
    assert_eq!(
        scene.add(stale, Marker),
        Err(SceneError::UnknownObject { object: stale })
    );
    assert!(matches!(
        scene.has::<Marker>(stale),
        Err(SceneError::UnknownObject { .. })
    ));

    // The standard component.
    let moved = Transform::new(Vec3::new(1.0, 2.0, 3.0), Quat::IDENTITY, Vec3::splat(2.0));
    scene.add(object, moved).unwrap();
    assert_eq!(scene.get::<Transform>(object).unwrap(), &moved);
}

/// Registering a component type twice is fine.
pub fn registration<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    let mut scene = fresh(make);
    scene
        .register_component::<Health>()
        .expect("registering a type again is allowed");
    register_fixtures(&mut scene);
    scene
        .register_component::<Unregistered>()
        .expect("a new type can be registered later");
    let object = scene.create_object(ObjectDesc::new("o")).unwrap();
    scene.add(object, Unregistered { value: 9 }).unwrap();
    assert_eq!(scene.get::<Unregistered>(object).unwrap().value, 9);
}

#[derive(Clone, Debug, PartialEq)]
enum Seen {
    Created(ObjectId, Option<ObjectId>),
    Destroyed(ObjectId, ObjectUuid),
    Reparented(ObjectId, Option<ObjectId>, Option<ObjectId>),
    Renamed(ObjectId),
    Enabled(ObjectId, bool),
    Added(ObjectId, TypeKey),
    Removed(ObjectId, TypeKey),
}

fn listen(bus: &EventBus) -> (Arc<Mutex<Vec<Seen>>>, Vec<event::Subscription>) {
    let log: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let mut subscriptions = Vec::new();
    macro_rules! on {
        ($event:ty, |$e:ident| $seen:expr) => {{
            let log = Arc::clone(&log);
            subscriptions.push(bus.subscribe(move |$e: &$event| {
                log.lock().unwrap().push($seen);
            }));
        }};
    }
    on!(ObjectCreated, |e| Seen::Created(e.object, e.parent));
    on!(ObjectDestroyed, |e| Seen::Destroyed(e.object, e.uuid));
    on!(ObjectReparented, |e| Seen::Reparented(
        e.object,
        e.old_parent,
        e.new_parent
    ));
    on!(ObjectRenamed, |e| Seen::Renamed(e.object));
    on!(ObjectEnabledChanged, |e| Seen::Enabled(e.object, e.enabled));
    on!(ComponentAdded, |e| Seen::Added(e.object, e.component));
    on!(ComponentRemoved, |e| Seen::Removed(e.object, e.component));
    (log, subscriptions)
}

/// Every accepted change is announced once, in order; refused changes and no-ops are not; without a bus
/// nothing is announced.
pub fn events<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    let mut scene = fresh(make);
    assert!(scene.event_bus().is_none(), "a new scene has no bus");
    let bus = EventBus::new();
    let (log, _subscriptions) = listen(&bus);
    let take = || std::mem::take(&mut *log.lock().unwrap());

    // Before a bus is set, nothing is announced.
    let early = scene.create_object(ObjectDesc::new("early")).unwrap();
    scene.set_event_bus(Some(bus.clone()));
    assert!(scene.event_bus().is_some());
    assert!(take().is_empty());

    let a = scene.create_object(ObjectDesc::new("a")).unwrap();
    let b = scene
        .create_object(ObjectDesc::new("b").with_parent(a))
        .unwrap();
    assert_eq!(
        take(),
        vec![Seen::Created(a, None), Seen::Created(b, Some(a))]
    );

    scene.set_name(a, "renamed").unwrap();
    scene.set_name(a, "renamed").unwrap();
    scene.set_enabled(a, false).unwrap();
    scene.set_enabled(a, false).unwrap();
    assert_eq!(take(), vec![Seen::Renamed(a), Seen::Enabled(a, false)]);

    scene.add(a, Marker).unwrap();
    scene.remove::<Marker>(a).unwrap();
    assert_eq!(
        take(),
        vec![
            Seen::Added(a, key::<Marker>()),
            Seen::Removed(a, key::<Marker>())
        ]
    );

    scene.set_parent(b, Some(early)).unwrap();
    scene.set_parent(b, Some(early)).unwrap();
    scene.set_parent(b, None).unwrap();
    assert_eq!(
        take(),
        vec![
            Seen::Reparented(b, Some(a), Some(early)),
            Seen::Reparented(b, Some(early), None)
        ]
    );

    // Refused operations announce nothing.
    let _ = scene.add(a, Unregistered { value: 0 });
    let _ = scene.set_parent(early, Some(early));
    let _ = scene.create_object(ObjectDesc::new("dup").with_uuid(scene.uuid(a).unwrap()));
    assert!(take().is_empty(), "a refused change must not be announced");

    // Destroying announces every object, the descendants first, and nothing about components.
    let c = scene
        .create_object(ObjectDesc::new("c").with_parent(a))
        .unwrap();
    scene.add(c, Health::default()).unwrap();
    take();
    let (uuid_a, uuid_c) = (scene.uuid(a).unwrap(), scene.uuid(c).unwrap());
    scene.destroy_object(a).unwrap();
    assert_eq!(
        take(),
        vec![Seen::Destroyed(c, uuid_c), Seen::Destroyed(a, uuid_a)]
    );

    scene.set_event_bus(None);
    scene.create_object(ObjectDesc::new("quiet")).unwrap();
    assert!(
        take().is_empty(),
        "with the bus removed nothing is announced"
    );
}

/// `update` accepts a frame context.
pub fn update<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    let mut scene = fresh(make);
    let mut context = FrameContext::default();
    for _ in 0..3 {
        context = context.next(1.0 / 60.0);
        scene
            .update(&context)
            .expect("an update of a scene must succeed");
    }
    scene.create_object(ObjectDesc::new("o")).unwrap();
    scene.update(&context.next(0.0)).unwrap();
}

fn populate<S: Scene + ComponentRegistrar>(scene: &mut S) {
    let root = scene.create_object(ObjectDesc::new("root")).unwrap();
    scene
        .add(root, Transform::from_translation(Vec3::new(1.0, 2.0, 3.0)))
        .unwrap();
    let child = scene
        .create_object(ObjectDesc::new("child").with_parent(root).disabled())
        .unwrap();
    scene.add(child, Health { current: 3, max: 9 }).unwrap();
    scene.add(child, Label("a label".into())).unwrap();
    scene.add(child, Scratch { value: 5 }).unwrap();
    let grandchild = scene
        .create_object(ObjectDesc::new("grandchild").with_parent(child))
        .unwrap();
    scene.add(grandchild, Marker).unwrap();
    let second_root = scene.create_object(ObjectDesc::new("second root")).unwrap();
    scene
        .create_object(ObjectDesc::new("sibling").with_parent(root))
        .unwrap();
    scene.add(second_root, Marker).unwrap();
}

/// A scene is captured as neutral data, the data survives its `Value` and JSON forms, and applying it to a
/// fresh scene gives data that is equal.
pub fn scene_data_round_trip<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    let registry = fixture_registry();
    let mut original = fresh(make);
    populate(&mut original);

    let data = data::capture(&original, &registry).unwrap();
    assert_eq!(data.model, original.model());
    assert_eq!(data.objects.len(), 5);
    data.validate().unwrap();
    assert_eq!(
        data.objects
            .iter()
            .map(|o| o.name.as_str())
            .collect::<Vec<_>>(),
        ["root", "child", "grandchild", "sibling", "second root"],
        "parents come first, children in order, roots in order"
    );
    for object in &data.objects {
        assert!(
            object
                .components
                .iter()
                .all(|c| !c.type_path.ends_with("Scratch")),
            "transient components are not captured"
        );
        let paths: Vec<_> = object
            .components
            .iter()
            .map(|c| c.type_path.clone())
            .collect();
        let mut sorted_paths = paths.clone();
        sorted_paths.sort();
        assert_eq!(paths, sorted_paths, "components are sorted by type path");
    }
    assert!(!data.objects[1].enabled && data.objects[0].enabled);
    assert_eq!(data.objects[1].parent, Some(data.objects[0].uuid));

    assert_eq!(SceneData::from_value(&data.to_value()).unwrap(), data);
    // JSON has one number kind, so a float comes back as a wider one until it is bound to its type: the
    // text is compared through a scene, not as values.
    let text = data.to_json_string().unwrap();
    let from_text = SceneData::from_json_str(&text).unwrap();
    assert_eq!(from_text.objects.len(), data.objects.len(), "{text}");
    let mut via_text = fresh(make);
    data::apply(&mut via_text, &from_text, &registry).unwrap();
    assert_eq!(
        data::capture(&via_text, &registry).unwrap(),
        data,
        "JSON text keeps everything a scene holds"
    );

    let mut copy = fresh(make);
    let created = data::apply(&mut copy, &data, &registry).unwrap();
    assert_eq!(created.len(), 5);
    assert_eq!(copy.object_count(), 5);
    assert_eq!(
        data::capture(&copy, &registry).unwrap(),
        data,
        "applying then capturing gives the same data"
    );
    let child = copy.find_by_uuid(data.objects[1].uuid).unwrap();
    assert_eq!(
        copy.get::<Health>(child).unwrap(),
        &Health { current: 3, max: 9 }
    );
    assert!(!copy.has::<Scratch>(child).unwrap());
    assert!(!copy.is_enabled(child).unwrap());
}

/// An `apply` that fails leaves the scene as it was.
pub fn scene_data_apply_is_atomic<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    let registry = fixture_registry();
    let mut original = fresh(make);
    populate(&mut original);
    let good = data::capture(&original, &registry).unwrap();

    // A component type nobody knows.
    let mut unknown = good.clone();
    unknown.objects[2].components.push(ComponentData {
        type_path: "no::SuchType".into(),
        value: serialization::Value::Null,
    });
    let mut target = fresh(make);
    assert!(matches!(
        data::apply(&mut target, &unknown, &registry),
        Err(SceneDataError::UnregisteredComponent { .. })
    ));
    assert_eq!(target.object_count(), 0, "a failed apply is rolled back");

    // A uuid that the scene already has, found only after other objects were made.
    let mut busy = fresh(make);
    let taken = good.objects[3].uuid;
    busy.create_object(ObjectDesc::new("taken").with_uuid(taken))
        .unwrap();
    assert!(matches!(
        data::apply(&mut busy, &good, &registry),
        Err(SceneDataError::Scene(SceneError::DuplicateUuid { .. }))
    ));
    assert_eq!(
        busy.object_count(),
        1,
        "the objects made before the failure are removed"
    );
    assert!(busy.find_by_uuid(taken).is_some(), "what was there stays");

    // A component value of the wrong shape.
    let mut broken = good.clone();
    broken.objects[1].components[0].value = serialization::Value::String("not a struct".into());
    let mut target = fresh(make);
    assert!(matches!(
        data::apply(&mut target, &broken, &registry),
        Err(SceneDataError::ComponentRead { .. })
    ));
    assert_eq!(target.object_count(), 0);

    // Data that contradicts itself is refused before anything is made.
    let mut looped = good.clone();
    looped.objects[0].parent = Some(looped.objects[2].uuid);
    let mut target = fresh(make);
    assert!(matches!(
        data::apply(&mut target, &looped, &registry),
        Err(SceneDataError::ParentCycle { .. })
    ));
    assert_eq!(target.object_count(), 0);
}

/// Data whose children come before their parents is accepted.
pub fn scene_data_accepts_any_order<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    let registry = fixture_registry();
    let mut original = fresh(make);
    populate(&mut original);
    let mut data = data::capture(&original, &registry).unwrap();
    data.objects.reverse();

    let mut copy = fresh(make);
    data::apply(&mut copy, &data, &registry).unwrap();
    assert_eq!(copy.object_count(), 5);
    let root = copy
        .find_by_uuid(data.objects.iter().find(|o| o.name == "root").unwrap().uuid)
        .unwrap();
    assert_eq!(copy.children(root).unwrap().len(), 2);
    for id in copy.objects() {
        let uuid = copy.uuid(id).unwrap();
        let wanted = data.objects.iter().find(|o| o.uuid == uuid).unwrap().parent;
        let actual = copy.parent(id).unwrap().map(|p| copy.uuid(p).unwrap());
        assert_eq!(
            actual, wanted,
            "the hierarchy is rebuilt whatever the order"
        );
    }
}

/// A hierarchy thousands of levels deep can be built, captured, applied and destroyed (nothing recurses).
pub fn deep_hierarchy<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    // Miri is slow; the point (no recursion) shows at a smaller depth too.
    const DEPTH: usize = if cfg!(miri) { 300 } else { 5_000 };
    let registry = fixture_registry();
    let mut scene = fresh(make);
    let root = scene.create_object(ObjectDesc::new("0")).unwrap();
    let mut last = root;
    for level in 1..DEPTH {
        last = scene
            .create_object(ObjectDesc::new(level.to_string()).with_parent(last))
            .unwrap();
    }
    assert_eq!(scene.object_count(), DEPTH);
    assert!(scene.is_active(last).unwrap());

    let data = data::capture(&scene, &registry).unwrap();
    assert_eq!(data.objects.len(), DEPTH);
    assert_eq!(data.objects[DEPTH - 1].name, (DEPTH - 1).to_string());
    data.validate().unwrap();

    let mut copy = fresh(make);
    data::apply(&mut copy, &data, &registry).unwrap();
    assert_eq!(copy.object_count(), DEPTH);

    scene.destroy_object(root).unwrap();
    assert_eq!(scene.object_count(), 0);
}

/// A reference finds its object, stays valid through scene data, and finds nothing once the object is gone.
///
/// # Panics
///
/// If the scene breaks one of these rules.
pub fn object_references<S: Scene + ComponentRegistrar>(make: &impl Fn() -> S) {
    let mut scene = fresh(make);
    // The owner comes first, so loading meets the reference before the object it names.
    let owner = scene.create_object(ObjectDesc::new("Camera")).unwrap();
    let target = scene.create_object(ObjectDesc::new("Player")).unwrap();
    let reference = ObjectRef::to(&scene, target).unwrap();
    scene.add(owner, Link { target: reference }).unwrap();
    assert_eq!(
        reference.resolve(&scene),
        Some(target),
        "a reference must find its object"
    );

    let registry = fixture_registry();
    let data = data::capture(&scene, &registry).unwrap();
    let text = data.to_json_string().unwrap();
    let back = SceneData::from_json_str(&text).unwrap();
    let mut loaded = fresh(make);
    data::apply(&mut loaded, &back, &registry).unwrap();
    let new_owner = loaded.find_by_uuid(scene.uuid(owner).unwrap()).unwrap();
    let loaded_reference = loaded.get::<Link>(new_owner).unwrap().target;
    assert_eq!(
        loaded_reference, reference,
        "a saved reference must not change"
    );
    assert_eq!(
        loaded_reference.resolve(&loaded),
        loaded.find_by_uuid(scene.uuid(target).unwrap()),
        "a loaded reference must find the loaded object"
    );

    scene.destroy_object(target).unwrap();
    assert_eq!(
        reference.resolve(&scene),
        None,
        "a reference to a destroyed object must find nothing"
    );
}
