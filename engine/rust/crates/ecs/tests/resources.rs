//! Resources: the world's own API, the `Res` / `ResMut` parameters, what they mean for the schedule, and that
//! parallel runs change nothing.

use ecs::{Query, Res, ResMut, Schedule, ScheduleError, SystemCommands, SystemError, World};
use object_system::FrameContext;
use reflection::Reflect;
use threading::{PoolConfig, ThreadPool, WorkerCount};

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_resource_tests::Counter")]
struct Counter(u32);

#[derive(Debug, Default, PartialEq)]
struct Clock {
    seconds: f32,
}

#[derive(Debug, Default, PartialEq)]
struct Score(u32);

#[derive(Debug, Default, PartialEq)]
struct Log(Vec<String>);

fn pool(workers: usize) -> ThreadPool {
    ThreadPool::new(PoolConfig::new().with_workers(WorkerCount::Exact(workers))).unwrap()
}

fn frame(delta: f32) -> FrameContext {
    FrameContext::default().next(delta)
}

fn schedule_with(systems: impl FnOnce(&mut Schedule) -> Result<(), ScheduleError>) -> Schedule {
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    systems(&mut schedule).unwrap();
    schedule
}

#[test]
fn the_world_holds_one_resource_per_type() {
    let mut world = World::new();
    assert!(!world.contains_resource::<Score>());
    assert_eq!(world.resource::<Score>(), None);
    assert_eq!(world.insert_resource(Score(1)), None);
    assert_eq!(world.insert_resource(Score(2)), Some(Score(1)));
    assert_eq!(world.resource::<Score>(), Some(&Score(2)));
    world.resource_mut::<Score>().unwrap().0 += 5;
    assert_eq!(world.remove_resource::<Score>(), Some(Score(7)));
    assert_eq!(world.remove_resource::<Score>(), None);
}

#[test]
fn different_types_do_not_share_a_slot() {
    let mut world = World::new();
    world.insert_resource(Score(3));
    world.insert_resource(Clock { seconds: 1.5 });
    assert_eq!(world.resource::<Score>(), Some(&Score(3)));
    assert_eq!(world.resource::<Clock>(), Some(&Clock { seconds: 1.5 }));
}

#[test]
fn init_resource_keeps_a_value_that_is_there() {
    let mut world = World::new();
    world.init_resource::<Score>();
    world.resource_mut::<Score>().unwrap().0 = 9;
    world.init_resource::<Score>();
    assert_eq!(world.resource::<Score>(), Some(&Score(9)));
}

fn tick(frame: ecs::Frame, mut clock: ResMut<Clock>) {
    clock.seconds += frame.delta_seconds;
}

fn read_clock(clock: Res<Clock>, mut score: ResMut<Score>) {
    score.0 = (clock.seconds * 10.0).round() as u32;
}

#[test]
fn systems_read_and_change_resources() {
    let mut world = World::new();
    world.insert_resource(Clock::default());
    world.insert_resource(Score::default());
    let mut schedule = schedule_with(|schedule| {
        schedule.add_system("update", tick)?;
        schedule.add_system("update", read_clock)?;
        Ok(())
    });
    for _ in 0..3 {
        assert!(schedule.run(&mut world, &frame(0.5), None).is_ok());
    }
    assert_eq!(world.resource::<Clock>().unwrap().seconds, 1.5);
    assert_eq!(world.resource::<Score>(), Some(&Score(15)));
}

#[test]
fn a_system_with_a_missing_resource_is_skipped_and_reported() {
    let mut world = World::new();
    world.insert_resource(Score::default());
    let mut schedule = schedule_with(|schedule| {
        schedule.add_named_system("update", "needs_clock", read_clock)?;
        schedule.add_named_system("update", "bump", |mut score: ResMut<Score>| score.0 += 1)?;
        Ok(())
    });
    let report = schedule.run(&mut world, &frame(0.1), None);
    assert!(!report.is_ok());
    assert_eq!(report.skipped().len(), 1);
    let skipped = &report.skipped()[0];
    assert_eq!(skipped.stage, "update");
    assert_eq!(skipped.system, "needs_clock");
    assert_eq!(skipped.missing.len(), 1);
    assert!(skipped.missing[0].ends_with("Clock"));
    // The other system ran.
    assert_eq!(world.resource::<Score>(), Some(&Score(1)));

    // Once the resource exists the system runs.
    world.insert_resource(Clock { seconds: 2.0 });
    let report = schedule.run(&mut world, &frame(0.1), None);
    assert!(report.is_ok());
    assert_eq!(world.resource::<Score>(), Some(&Score(21)));
}

#[test]
fn optional_parameters_run_without_the_resource() {
    let mut world = World::new();
    world.insert_resource(Log::default());
    let mut schedule = schedule_with(|schedule| {
        schedule.add_system(
            "update",
            |clock: Option<Res<Clock>>, mut log: ResMut<Log>| {
                log.0.push(format!("clock: {}", clock.is_some()));
            },
        )?;
        schedule.add_system(
            "update",
            |score: Option<ResMut<Score>>, mut log: ResMut<Log>| {
                if let Some(mut score) = score {
                    score.0 += 1;
                }
                log.0.push("score".to_owned());
            },
        )?;
        Ok(())
    });
    assert!(schedule.run(&mut world, &frame(0.1), None).is_ok());
    world.insert_resource(Clock::default());
    world.insert_resource(Score::default());
    assert!(schedule.run(&mut world, &frame(0.1), None).is_ok());
    assert_eq!(
        world.resource::<Log>().unwrap().0,
        ["clock: false", "score", "clock: true", "score"]
    );
    assert_eq!(world.resource::<Score>(), Some(&Score(1)));
}

#[test]
fn a_resource_used_twice_with_a_write_is_refused_when_the_system_is_made() {
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    let error = schedule
        .add_system("update", |_: Res<Score>, _: ResMut<Score>| {})
        .err()
        .expect("the system conflicts with itself");
    assert!(matches!(
        error,
        ScheduleError::System(SystemError::ConflictingResource { .. })
    ));
    let error = schedule
        .add_system("update", |_: ResMut<Score>, _: ResMut<Score>| {})
        .err()
        .expect("the system conflicts with itself");
    assert!(matches!(
        error,
        ScheduleError::System(SystemError::ConflictingResource { .. })
    ));
    // Two readers are fine.
    schedule
        .add_system("update", |_: Res<Score>, _: Option<Res<Score>>| {})
        .unwrap();
}

#[test]
fn resources_decide_which_systems_may_share_a_wave() {
    let schedule = schedule_with(|schedule| {
        schedule.add_named_system("update", "write_score", |_: ResMut<Score>| {})?;
        schedule.add_named_system("update", "write_clock", |_: ResMut<Clock>| {})?;
        schedule.add_named_system("update", "read_score", |_: Res<Score>| {})?;
        schedule.add_named_system("update", "read_score_too", |_: Res<Score>| {})?;
        schedule.add_named_system("update", "write_score_again", |_: ResMut<Score>| {})?;
        Ok(())
    });
    assert_eq!(
        schedule.waves("update").unwrap(),
        vec![
            vec!["write_score", "write_clock"],
            vec!["read_score", "read_score_too"],
            vec!["write_score_again"],
        ]
    );
}

#[test]
fn queries_and_resources_are_independent_in_the_graph() {
    let schedule = schedule_with(|schedule| {
        schedule.add_named_system("update", "a", |_: Query<&mut Counter>, _: ResMut<Score>| {})?;
        schedule.add_named_system("update", "b", |_: Query<&mut Counter>| {})?;
        schedule.add_named_system("update", "c", |_: ResMut<Clock>| {})?;
        Ok(())
    });
    // `a` and `b` conflict on the component, `c` touches neither.
    assert_eq!(
        schedule.waves("update").unwrap(),
        vec![vec!["a", "c"], vec!["b"]]
    );
}

#[test]
fn the_access_of_a_system_lists_its_resources() {
    let made =
        ecs::IntoSystem::into_system(|_: Res<Clock>, _: ResMut<Score>, _: Option<Res<Log>>| {})
            .unwrap();
    let access = made.resources();
    assert_eq!(access.reads().len(), 2);
    assert_eq!(access.writes().len(), 1);
    assert_eq!(access.required().len(), 2);
    assert!(!access.is_empty());
}

#[test]
fn commands_put_resources_in_the_world_for_the_next_stage() {
    let mut world = World::new();
    let mut schedule = Schedule::new();
    schedule.add_stage("first").unwrap();
    schedule.add_stage("second").unwrap();
    schedule
        .add_system("first", |mut commands: SystemCommands| {
            commands.insert_resource(Score(40));
        })
        .unwrap();
    schedule
        .add_named_system("second", "adds", |mut score: ResMut<Score>| score.0 += 2)
        .unwrap();
    let report = schedule.run(&mut world, &frame(0.0), None);
    assert!(report.is_ok(), "{:?}", report.skipped());
    assert_eq!(world.resource::<Score>(), Some(&Score(42)));

    schedule
        .add_system("second", |mut commands: SystemCommands| {
            commands.remove_resource::<Score>();
        })
        .unwrap();
    // The first run of the second stage still sees it; the stage's commands then remove it.
    let _ = schedule.run(&mut world, &frame(0.0), None);
    assert!(!world.contains_resource::<Score>());
}

// Many systems on a few resources and components; the world must come out the same without a pool, on a pool
// of one thread and on a pool of several.
fn build_busy_world() -> (World, Schedule) {
    let mut world = World::new();
    world.insert_resource(Score::default());
    world.insert_resource(Clock::default());
    world.insert_resource(Log::default());
    for index in 0..50 {
        let entity = world.spawn();
        world.insert(entity, Counter(index)).unwrap();
    }
    let schedule = schedule_with(|schedule| {
        schedule.add_system("update", tick)?;
        schedule.add_named_system(
            "update",
            "sum",
            |counters: Query<&Counter>, mut score: ResMut<Score>| {
                score.0 = counters.iter().map(|counter| counter.0).sum();
            },
        )?;
        schedule.add_named_system(
            "update",
            "bump",
            |mut counters: Query<&mut Counter>, clock: Res<Clock>| {
                for mut counter in counters.iter_mut() {
                    counter.0 += clock.seconds as u32 + 1;
                }
            },
        )?;
        schedule.add_named_system(
            "update",
            "log",
            |score: Res<Score>, mut log: ResMut<Log>| {
                log.0.push(format!("{}", score.0));
            },
        )?;
        schedule.add_named_system(
            "update",
            "other",
            |clock: Res<Clock>, counters: Query<&Counter>| {
                assert!(clock.seconds >= 0.0 && !counters.is_empty());
            },
        )?;
        Ok(())
    });
    (world, schedule)
}

fn run_busy(pool: Option<&ThreadPool>) -> (Vec<String>, u32, f32) {
    let (mut world, mut schedule) = build_busy_world();
    for _ in 0..6 {
        assert!(schedule.run(&mut world, &frame(0.5), pool).is_ok());
    }
    (
        world.resource::<Log>().unwrap().0.clone(),
        world.resource::<Score>().unwrap().0,
        world.resource::<Clock>().unwrap().seconds,
    )
}

#[test]
fn a_pool_gives_the_same_world_as_no_pool() {
    let reference = run_busy(None);
    for workers in [1, 2, 4] {
        let pool = pool(workers);
        for _ in 0..(if cfg!(miri) { 1 } else { 10 }) {
            assert_eq!(run_busy(Some(&pool)), reference, "workers = {workers}");
        }
    }
}
