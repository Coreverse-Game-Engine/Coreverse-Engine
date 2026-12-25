//! Events between systems, their lifetime, their cursors, and the bridge to the `event` bus.

use std::sync::{Arc, Mutex};

use ecs::{
    BridgeError, EventReader, EventWriter, ResMut, Schedule, ScheduleError, SystemCommands,
    SystemError, World,
};
use event::EventBus;
use object_system::events::ObjectCreated;
use object_system::{FrameContext, ObjectDesc, Scene};
use threading::{PoolConfig, ThreadPool, WorkerCount};

#[derive(Clone, Debug, PartialEq)]
struct Hit(u32);

#[derive(Clone, Debug, PartialEq)]
struct Jump;

#[derive(Debug, Default, PartialEq)]
struct Seen(Vec<(String, u32)>);

fn pool(workers: usize) -> ThreadPool {
    ThreadPool::new(PoolConfig::new().with_workers(WorkerCount::Exact(workers))).unwrap()
}

fn frame() -> FrameContext {
    FrameContext::default().next(0.0)
}

fn one_stage(systems: impl FnOnce(&mut Schedule) -> Result<(), ScheduleError>) -> Schedule {
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    systems(&mut schedule).unwrap();
    schedule
}

fn reader_named(name: &'static str) -> impl FnMut(EventReader<Hit>, ResMut<Seen>) + Send + 'static {
    move |mut hits, mut seen| {
        for hit in hits.read() {
            seen.0.push((name.to_owned(), hit.0));
        }
    }
}

#[test]
fn a_reader_after_a_writer_sees_the_events_of_the_same_frame() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    let mut schedule = one_stage(|schedule| {
        schedule.add_system("update", |mut out: EventWriter<Hit>| {
            out.send(Hit(1));
            out.send_batch([Hit(2), Hit(3)]);
        })?;
        schedule.add_system("update", reader_named("r"))?;
        Ok(())
    });
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert_eq!(
        world.resource::<Seen>().unwrap().0,
        [
            ("r".to_owned(), 1),
            ("r".to_owned(), 2),
            ("r".to_owned(), 3)
        ]
    );
}

#[test]
fn a_reader_before_the_writer_sees_them_in_the_next_frame() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    let mut schedule = one_stage(|schedule| {
        schedule.add_system("update", reader_named("r"))?;
        schedule.add_system("update", |mut out: EventWriter<Hit>| out.send(Hit(7)))?;
        Ok(())
    });
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert!(world.resource::<Seen>().unwrap().0.is_empty());
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    // Seen once, although the event is still kept: the reader has a cursor.
    assert_eq!(world.resource::<Seen>().unwrap().0, [("r".to_owned(), 7)]);
}

#[test]
fn an_event_is_readable_for_two_frames_and_then_gone() {
    let mut world = World::new();
    world.send_event(Hit(1));
    assert_eq!(world.events::<Hit>().unwrap().len(), 1);
    world.advance_events();
    assert_eq!(world.events::<Hit>().unwrap().len(), 1);
    world.send_event(Hit(2));
    assert_eq!(world.events::<Hit>().unwrap().len(), 2);
    world.advance_events();
    // Hit(1) is two frames old now.
    let kept: Vec<u32> = world
        .events::<Hit>()
        .unwrap()
        .iter()
        .map(|hit| hit.0)
        .collect();
    assert_eq!(kept, [2]);
    assert_eq!(world.events::<Hit>().unwrap().total(), 2);
    world.advance_events();
    assert!(world.events::<Hit>().unwrap().is_empty());
}

#[test]
fn every_reader_parameter_has_its_own_cursor() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    let mut schedule = one_stage(|schedule| {
        schedule.add_system("update", |mut out: EventWriter<Hit>| out.send(Hit(5)))?;
        schedule.add_system("update", reader_named("a"))?;
        schedule.add_system("update", reader_named("b"))?;
        Ok(())
    });
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    let seen = &world.resource::<Seen>().unwrap().0;
    // Both readers see each of the two events (one per frame) once.
    let count = |name: &str| seen.iter().filter(|(who, _)| who == name).count();
    assert_eq!((count("a"), count("b")), (2, 2));
}

#[test]
fn a_reader_can_look_without_reading_and_clear() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    world.send_event(Hit(1));
    world.send_event(Hit(2));
    let mut schedule = one_stage(|schedule| {
        schedule.add_system(
            "update",
            |mut hits: EventReader<Hit>, mut seen: ResMut<Seen>| {
                assert_eq!(hits.len(), 2);
                assert!(!hits.is_empty());
                hits.clear();
                assert!(hits.is_empty());
                assert_eq!(hits.read().count(), 0);
                seen.0.push(("done".to_owned(), 0));
            },
        )?;
        Ok(())
    });
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert_eq!(world.resource::<Seen>().unwrap().0.len(), 1);
}

#[test]
fn a_writer_and_a_reader_of_one_type_cannot_share_a_system() {
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    let error = schedule
        .add_system("update", |_: EventReader<Hit>, _: EventWriter<Hit>| {})
        .err()
        .expect("the parameters conflict");
    assert!(matches!(
        error,
        ScheduleError::System(SystemError::ConflictingResource { .. })
    ));
    // Different types are fine.
    schedule
        .add_system("update", |_: EventReader<Hit>, _: EventWriter<Jump>| {})
        .unwrap();
}

#[test]
fn writers_and_readers_of_one_type_keep_their_order_and_other_types_overlap() {
    let schedule = one_stage(|schedule| {
        schedule.add_named_system("update", "w1", |_: EventWriter<Hit>| {})?;
        schedule.add_named_system("update", "r1", |_: EventReader<Hit>| {})?;
        schedule.add_named_system("update", "r2", |_: EventReader<Hit>| {})?;
        schedule.add_named_system("update", "w2", |_: EventWriter<Hit>| {})?;
        schedule.add_named_system("update", "j", |_: EventWriter<Jump>| {})?;
        Ok(())
    });
    assert_eq!(
        schedule.waves("update").unwrap(),
        vec![vec!["w1", "j"], vec!["r1", "r2"], vec!["w2"]]
    );
}

#[test]
fn commands_send_events_that_the_next_stage_reads() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    let mut schedule = Schedule::new();
    schedule.add_stage("first").unwrap();
    schedule.add_stage("second").unwrap();
    schedule
        .add_system("first", |mut commands: SystemCommands| {
            commands.send_event(Hit(9))
        })
        .unwrap();
    schedule.add_system("second", reader_named("r")).unwrap();
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert_eq!(world.resource::<Seen>().unwrap().0, [("r".to_owned(), 9)]);
}

#[test]
fn a_pool_gives_the_same_events_as_no_pool() {
    let run = |pool: Option<&ThreadPool>| {
        let mut world = World::new();
        world.insert_resource(Seen::default());
        let mut schedule = one_stage(|schedule| {
            schedule.add_system("update", |mut out: EventWriter<Hit>| {
                out.send_batch((0..20).map(Hit))
            })?;
            schedule.add_system("update", |mut out: EventWriter<Jump>| out.send(Jump))?;
            schedule.add_system("update", reader_named("a"))?;
            schedule.add_system("update", reader_named("b"))?;
            schedule.add_system(
                "update",
                |mut jumps: EventReader<Jump>, mut seen: ResMut<Seen>| {
                    seen.0
                        .push(("jumps".to_owned(), jumps.read().count() as u32));
                },
            )?;
            Ok(())
        });
        for _ in 0..4 {
            assert!(schedule.run(&mut world, &frame(), pool).is_ok());
        }
        std::mem::take(&mut world.resource_mut::<Seen>().unwrap().0)
    };
    let reference = run(None);
    for workers in [1, 3] {
        let pool = pool(workers);
        for _ in 0..(if cfg!(miri) { 1 } else { 10 }) {
            let mut got = run(Some(&pool));
            let mut want = reference.clone();
            // `a` and `b` read the same queue and may log in either order inside their wave.
            got.sort();
            want.sort();
            assert_eq!(got, want, "workers = {workers}");
        }
    }
}

// The bridge to the bus.

#[test]
fn forwarded_events_reach_the_bus_once_each_at_the_end_of_the_stage() {
    let bus = EventBus::new();
    let received = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&received);
    let _subscription = bus.subscribe(move |hit: &Hit| sink.lock().unwrap().push(hit.0));

    let mut world = World::new();
    world.set_event_bus(Some(bus));
    world.forward_events::<Hit>().unwrap();
    world.forward_events::<Hit>().unwrap();
    let mut schedule = one_stage(|schedule| {
        schedule.add_system("update", |mut out: EventWriter<Hit>| {
            out.send(Hit(1));
            out.send(Hit(2));
        })?;
        Ok(())
    });
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert_eq!(*received.lock().unwrap(), [1, 2]);
    // The events are still in the world's queue for the next frame, but are not published again.
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert_eq!(*received.lock().unwrap(), [1, 2, 1, 2]);
    assert_eq!(world.events::<Hit>().unwrap().total(), 4);
}

#[test]
fn events_that_exist_before_forwarding_starts_are_not_announced() {
    let bus = EventBus::new();
    let received = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&received);
    let _subscription = bus.subscribe(move |hit: &Hit| sink.lock().unwrap().push(hit.0));
    let mut world = World::new();
    world.set_event_bus(Some(bus));
    world.send_event(Hit(1));
    world.forward_events::<Hit>().unwrap();
    world.send_event(Hit(2));
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert_eq!(*received.lock().unwrap(), [2]);
}

#[test]
fn what_is_published_on_the_bus_becomes_an_event_of_the_world_next_frame() {
    let bus = EventBus::new();
    let mut world = World::new();
    world.insert_resource(Seen::default());
    world.set_event_bus(Some(bus.clone()));
    world.receive_events::<Hit>().unwrap();
    let mut schedule = one_stage(|schedule| {
        schedule.add_system("update", reader_named("bus"))?;
        Ok(())
    });
    bus.publish(&Hit(4));
    bus.publish(&Hit(5));
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert_eq!(
        world.resource::<Seen>().unwrap().0,
        [("bus".to_owned(), 4), ("bus".to_owned(), 5)]
    );
}

#[test]
fn the_bus_can_be_set_after_receiving_was_asked_for_and_can_be_replaced() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    world.receive_events::<Hit>().unwrap();
    let first = EventBus::new();
    world.set_event_bus(Some(first.clone()));
    assert_eq!(first.publish(&Hit(1)), 1);
    let second = EventBus::new();
    world.set_event_bus(Some(second.clone()));
    // The old bus lost its subscriber, the new one has it.
    assert_eq!(first.publish(&Hit(2)), 0);
    assert_eq!(second.publish(&Hit(3)), 1);
    let mut schedule = one_stage(|schedule| {
        schedule.add_system("update", reader_named("r"))?;
        Ok(())
    });
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    // Hit(1) arrived before the bus was replaced and is still in the inbox.
    assert_eq!(
        world.resource::<Seen>().unwrap().0,
        [("r".to_owned(), 1), ("r".to_owned(), 3)]
    );
}

#[test]
fn the_events_of_the_scene_contract_can_be_read_by_systems() {
    let mut world = World::new();
    world.set_event_bus(Some(EventBus::new()));
    world.receive_events::<ObjectCreated>().unwrap();
    let mut schedule = one_stage(|schedule| {
        schedule.add_system(
            "update",
            |mut created: EventReader<ObjectCreated>, mut seen: ResMut<Seen>| {
                for _ in created.read() {
                    seen.0.push(("created".to_owned(), 0));
                }
            },
        )?;
        Ok(())
    });
    world.insert_resource(Seen::default());
    world.create_object(ObjectDesc::new("a")).unwrap();
    world.create_object(ObjectDesc::new("b")).unwrap();
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert_eq!(world.resource::<Seen>().unwrap().0.len(), 2);
}

#[test]
fn bridging_one_type_in_both_directions_is_refused() {
    let mut world = World::new();
    world.forward_events::<Hit>().unwrap();
    assert!(matches!(
        world.receive_events::<Hit>(),
        Err(BridgeError::EchoLoop { .. })
    ));
    world.receive_events::<Jump>().unwrap();
    assert!(matches!(
        world.forward_events::<Jump>(),
        Err(BridgeError::EchoLoop { .. })
    ));
}
