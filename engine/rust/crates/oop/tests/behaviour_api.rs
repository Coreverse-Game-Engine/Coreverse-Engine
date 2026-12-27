//! Searches, resources and events.

use std::panic::{AssertUnwindSafe, catch_unwind};

use event::EventBus;
use object_system::events::ObjectDestroyed;
use object_system::{ComponentRegistrar, FrameContext, ObjectDesc, ObjectId, Scene, SceneExt};
use oop::{Behaviour, OopScene, UpdateContext};
use reflection::Reflect;

#[derive(Default, Reflect)]
#[reflect(name = "oop_api::Mark")]
struct Mark {}

#[derive(Clone, Debug, PartialEq)]
struct Ping(u32);

/// What the listeners heard, in order.
#[derive(Default)]
struct Heard(Vec<u32>);

/// Sends a ping in every update.
#[derive(Default, Reflect)]
#[reflect(name = "oop_api::Sender")]
struct Sender {
    next: u32,
}

impl Behaviour for Sender {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        self.next += 1;
        cx.send_event(Ping(self.next));
    }
}

/// Writes down the pings it can read.
#[derive(Default, Reflect)]
#[reflect(name = "oop_api::Listener")]
struct Listener {}

impl Behaviour for Listener {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        let pings: Vec<u32> = cx.events::<Ping>().iter().map(|ping| ping.0).collect();
        if let Some(heard) = cx.resource_mut::<Heard>() {
            heard.0.extend(pings);
        }
    }
}

fn update(scene: &mut OopScene) {
    scene.update(&FrameContext::default().next(0.01)).unwrap();
}

fn add(scene: &mut OopScene, desc: ObjectDesc) -> ObjectId {
    scene.create_object(desc).unwrap()
}

#[test]
fn searches_follow_the_hierarchy() {
    let mut scene = OopScene::new();
    scene.register_component::<Mark>().unwrap();
    let a = add(&mut scene, ObjectDesc::new("a"));
    let b = add(&mut scene, ObjectDesc::new("b"));
    let a1 = add(&mut scene, ObjectDesc::new("x").with_parent(a));
    let a2 = add(&mut scene, ObjectDesc::new("x").with_parent(a1));
    for id in [b, a2] {
        scene.add(id, Mark {}).unwrap();
    }
    assert_eq!(scene.find::<Mark>(), Some(a2));
    assert_eq!(scene.find_all::<Mark>(), [a2, b]);
    assert_eq!(scene.find_in_children::<Mark>(a), Some(a2));
    assert_eq!(scene.find_in_children::<Mark>(b), Some(b));
    assert_eq!(scene.find_in_parents::<Mark>(a2), Some(a2));
    assert_eq!(scene.find_in_parents::<Mark>(a1), None);
    assert_eq!(scene.find_by_name("x"), Some(a1));
    assert_eq!(scene.find_child(a, "x"), Some(a1));
    assert_eq!(scene.find_child(b, "x"), None);
    scene.destroy_object(a).unwrap();
    assert_eq!(scene.find_in_children::<Mark>(a), None);
    assert_eq!(scene.find_in_parents::<Mark>(a2), None);
    assert_eq!(scene.find_by_name("x"), None);
}

#[test]
fn a_resource_can_be_lent_out_with_the_scene() {
    let mut scene = OopScene::new();
    assert_eq!(scene.insert_resource(1_u32), None);
    assert_eq!(scene.insert_resource(2_u32), Some(1));
    let seen = scene.resource_scope(|scene, value: &mut u32| {
        assert!(!scene.contains_resource::<u32>());
        *value += 1;
        *value
    });
    assert_eq!((seen, scene.resource::<u32>()), (Some(3), Some(&3)));

    let caught = catch_unwind(AssertUnwindSafe(|| {
        scene.resource_scope(|_, _: &mut u32| panic!("on purpose"))
    }));
    assert!(caught.is_err());
    assert_eq!(scene.resource::<u32>(), Some(&3));

    scene.resource_scope(|scene, _: &mut u32| scene.insert_resource(9_u32));
    assert_eq!(scene.remove_resource::<u32>(), Some(9));
    assert_eq!(scene.resource_scope(|_, _: &mut u32| ()), None);
}

#[test]
fn an_event_is_read_once_by_everyone_in_the_next_update() {
    let mut scene = OopScene::new();
    scene.register_behaviour::<Sender>().unwrap();
    scene.register_behaviour::<Listener>().unwrap();
    scene.insert_resource(Heard::default());
    // One listener runs before the sender and one after it.
    let first = add(&mut scene, ObjectDesc::new("first"));
    scene.add(first, Listener {}).unwrap();
    let sender = add(&mut scene, ObjectDesc::new("sender"));
    scene.add(sender, Sender::default()).unwrap();
    let last = add(&mut scene, ObjectDesc::new("last"));
    scene.add(last, Listener {}).unwrap();

    update(&mut scene);
    assert!(scene.resource::<Heard>().unwrap().0.is_empty());
    update(&mut scene);
    update(&mut scene);
    assert_eq!(scene.resource::<Heard>().unwrap().0, [1, 1, 2, 2]);
    assert_eq!(scene.events::<Ping>(), [Ping(2)]);
}

#[test]
fn bus_events_reach_the_behaviours_until_the_scene_stops_listening() {
    let bus = EventBus::new();
    let mut scene = OopScene::new();
    scene.set_event_bus(Some(bus.clone()));
    scene.receive_bus_events::<Ping>(&bus);
    // Replaces the first subscription instead of adding a second.
    scene.receive_bus_events::<Ping>(&bus);
    scene.receive_bus_events::<ObjectDestroyed>(&bus);
    assert_eq!(bus.subscriber_count::<Ping>(), 1);

    scene.send_event(Ping(1));
    bus.publish(&Ping(2));
    let gone = add(&mut scene, ObjectDesc::new("gone"));
    scene.destroy_object(gone).unwrap();
    assert!(scene.events::<Ping>().is_empty());
    update(&mut scene);
    assert_eq!(scene.events::<Ping>(), [Ping(1), Ping(2)]);
    assert_eq!(scene.events::<ObjectDestroyed>()[0].object, gone);

    bus.publish(&Ping(3));
    scene.stop_receiving_bus_events::<Ping>();
    update(&mut scene);
    assert!(scene.events::<Ping>().is_empty());
    assert_eq!(bus.subscriber_count::<Ping>(), 0);
    drop(scene);
    assert_eq!(bus.subscriber_count::<ObjectDestroyed>(), 0);
}
