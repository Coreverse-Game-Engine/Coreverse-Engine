//! Systems and the schedule: what they see, what they may run together, and that parallel runs change nothing.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ecs::{
    Entity, Frame, Query, QueryError, Schedule, ScheduleError, SystemCommands, SystemError, With,
    Without, World,
};
use object_system::conformance::fixture_registry;
use object_system::data::capture;
use object_system::{FrameContext, ObjectDesc, Scene};
use reflection::Reflect;
use threading::{PoolConfig, ThreadPool, WorkerCount};

macro_rules! counter {
    ($name:ident, $path:literal) => {
        #[derive(Clone, Debug, Default, PartialEq, Reflect)]
        #[reflect(name = $path)]
        struct $name(u32);
    };
}
counter!(A, "ecs_system_tests::A");
counter!(B, "ecs_system_tests::B");
counter!(C, "ecs_system_tests::C");

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_system_tests::Position")]
struct Position {
    x: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_system_tests::Velocity")]
struct Velocity {
    dx: f32,
}

fn pool(workers: usize) -> ThreadPool {
    ThreadPool::new(PoolConfig::new().with_workers(WorkerCount::Exact(workers))).unwrap()
}

fn frame(delta: f32) -> FrameContext {
    FrameContext::default().next(delta)
}

fn movement(mut movers: Query<(&mut Position, &Velocity)>, frame: Frame) {
    for (mut position, velocity) in movers.iter_mut() {
        position.x += velocity.dx * frame.delta_seconds;
    }
}

#[test]
fn a_system_function_runs_on_every_update_of_the_world() {
    let mut world = World::new();
    world.schedule_mut().add_stage("update").unwrap();
    world.schedule_mut().add_system("update", movement).unwrap();
    let mover = world.spawn();
    world.insert(mover, Position { x: 1.0 }).unwrap();
    world.insert(mover, Velocity { dx: 4.0 }).unwrap();
    let still = world.spawn();
    world.insert(still, Position { x: 7.0 }).unwrap();

    let first = frame(0.5);
    world.update(&first).unwrap();
    world.update(&first.next(0.25)).unwrap();
    assert_eq!(world.get::<Position>(mover).unwrap().x, 4.0);
    assert_eq!(world.get::<Position>(still).unwrap().x, 7.0);
    let report = world.last_schedule_report().unwrap();
    assert!(report.is_ok());
    assert_eq!(report.stages().len(), 1);
    assert_eq!(
        (report.stages()[0].systems, report.stages()[0].waves),
        (1, 1)
    );
}

fn write_a(_: Query<&mut A>) {}
fn write_b(_: Query<&mut B>) {}
fn read_a(_: Query<&A>) {}
fn read_ab(_: Query<(&A, &B)>) {}
fn write_a_with_b(_: Query<&mut A, With<B>>) {}
fn write_a_without_b(_: Query<&mut A, Without<B>>) {}

#[test]
fn systems_are_sorted_into_waves_by_what_they_touch() {
    let mut schedule = Schedule::new();
    schedule.add_stage("s").unwrap();
    schedule.add_named_system("s", "write_a", write_a).unwrap();
    schedule.add_named_system("s", "write_b", write_b).unwrap();
    schedule.add_named_system("s", "read_a", read_a).unwrap();
    schedule.add_named_system("s", "read_ab", read_ab).unwrap();
    schedule
        .add_named_system("s", "write_a_again", write_a)
        .unwrap();
    // write_a and write_b touch different types: one wave. read_a conflicts with write_a: after it.
    // read_ab conflicts with both writers; it can share a wave with read_a. The second write_a conflicts with all
    // that read or write A.
    assert_eq!(
        schedule.waves("s").unwrap(),
        vec![
            vec!["write_a", "write_b"],
            vec!["read_a", "read_ab"],
            vec!["write_a_again"]
        ]
    );
    assert!(schedule.waves("nope").is_none());
    assert_eq!(schedule.system_count(), 5);
    assert_eq!(schedule.stage_names(), ["s"]);
}

#[test]
fn writers_of_one_type_share_a_wave_when_no_entity_can_be_in_both_queries() {
    let mut schedule = Schedule::new();
    schedule.add_stage("s").unwrap();
    schedule
        .add_named_system("s", "with", write_a_with_b)
        .unwrap();
    schedule
        .add_named_system("s", "without", write_a_without_b)
        .unwrap();
    assert_eq!(schedule.waves("s").unwrap(), vec![vec!["with", "without"]]);
}

fn writes_a_reads_c(_: Query<&mut A>, _: Query<&C>) {}
fn reads_a_writes_b(_: Query<&A>, _: Query<&mut B>) {}

#[test]
fn two_systems_conflict_if_any_query_of_one_conflicts_with_any_query_of_the_other() {
    let mut schedule = Schedule::new();
    schedule.add_stage("s").unwrap();
    schedule
        .add_named_system("s", "writes_a", writes_a_reads_c)
        .unwrap();
    schedule
        .add_named_system("s", "reads_a", reads_a_writes_b)
        .unwrap();
    // The first system's write of A meets the second one's read of A, although each query of one is compatible
    // with some query of the other.
    assert_eq!(
        schedule.waves("s").unwrap(),
        vec![vec!["writes_a"], vec!["reads_a"]]
    );
}

static SUM_ONE: AtomicUsize = AtomicUsize::new(0);
static SUM_TWO: AtomicUsize = AtomicUsize::new(0);

fn sum_one(readers: Query<&A>) {
    SUM_ONE.store(readers.iter().map(|a| a.0 as usize).sum(), Ordering::SeqCst);
}

fn sum_two(readers: Query<(&A, Option<&B>)>) {
    SUM_TWO.store(
        readers.iter().map(|(a, _)| a.0 as usize).sum(),
        Ordering::SeqCst,
    );
}

#[test]
fn systems_that_only_read_one_column_share_it_in_one_wave() {
    let mut world = World::new();
    for n in 1..=4 {
        let e = world.spawn();
        world.insert(e, A(n)).unwrap();
        if n % 2 == 0 {
            world.insert(e, B(0)).unwrap();
        }
    }
    let mut schedule = Schedule::new();
    schedule.add_stage("s").unwrap();
    schedule.add_system("s", sum_one).unwrap();
    schedule.add_system("s", sum_two).unwrap();
    let pool = pool(2);
    let report = schedule.run(&mut world, &frame(0.0), Some(&pool));
    assert_eq!(report.stages()[0].waves, 1, "two readers do not conflict");
    assert_eq!(
        (
            SUM_ONE.load(Ordering::SeqCst),
            SUM_TWO.load(Ordering::SeqCst)
        ),
        (10, 10)
    );
}

#[test]
fn adding_systems_and_stages_reports_mistakes() {
    let mut schedule = Schedule::new();
    schedule.add_stage("s").unwrap();
    assert_eq!(
        schedule.add_stage("s").err(),
        Some(ScheduleError::DuplicateStage("s".into()))
    );
    assert_eq!(
        schedule.add_system("missing", write_a).err(),
        Some(ScheduleError::UnknownStage("missing".into()))
    );

    fn one_query_twice(_: Query<(&mut A, &A)>) {}
    assert!(matches!(
        schedule.add_system("s", one_query_twice).err(),
        Some(ScheduleError::System(SystemError::Query {
            source: QueryError::ConflictingAccess { .. },
            ..
        }))
    ));

    fn two_queries_that_clash(_: Query<&mut A>, _: Query<&A>) {}
    assert!(matches!(
        schedule.add_system("s", two_queries_that_clash).err(),
        Some(ScheduleError::System(SystemError::ConflictingParams {
            first: 0,
            second: 1,
            ..
        }))
    ));

    fn two_queues(_: SystemCommands, _: SystemCommands) {}
    assert!(matches!(
        schedule.add_system("s", two_queues).err(),
        Some(ScheduleError::System(SystemError::DuplicateParam {
            param: "SystemCommands",
            ..
        }))
    ));

    // Two queries of different types, or of one type that cannot meet, are fine.
    fn two_fine(_: Query<&mut A>, _: Query<&B>) {}
    fn disjoint(_: Query<&mut A, With<B>>, _: Query<&mut A, Without<B>>) {}
    schedule.add_system("s", two_fine).unwrap();
    schedule.add_system("s", disjoint).unwrap();
    assert_eq!(schedule.system_count(), 2, "refused systems were not added");
}

static LEFT_MET: AtomicBool = AtomicBool::new(false);
static RIGHT_MET: AtomicBool = AtomicBool::new(false);
static ARRIVED: AtomicUsize = AtomicUsize::new(0);

fn rendezvous() -> bool {
    ARRIVED.fetch_add(1, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(10);
    while ARRIVED.load(Ordering::SeqCst) < 2 {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::yield_now();
    }
    true
}

fn left(_: Query<&mut A>) {
    LEFT_MET.store(rendezvous(), Ordering::SeqCst);
}

fn right(_: Query<&mut B>) {
    RIGHT_MET.store(rendezvous(), Ordering::SeqCst);
}

#[test]
fn systems_that_do_not_conflict_really_run_at_the_same_time() {
    let mut world = World::new();
    let e = world.spawn();
    world.insert(e, A(0)).unwrap();
    world.insert(e, B(0)).unwrap();
    let mut schedule = Schedule::new();
    schedule.add_stage("s").unwrap();
    schedule.add_system("s", left).unwrap();
    schedule.add_system("s", right).unwrap();

    let pool = pool(4);
    let report = schedule.run(&mut world, &frame(0.1), Some(&pool));
    assert_eq!(report.stages()[0].waves, 1);
    assert!(
        LEFT_MET.load(Ordering::SeqCst) && RIGHT_MET.load(Ordering::SeqCst),
        "both systems must have been running at once to meet"
    );
}

fn spawn_one_per_source(sources: Query<(Entity, &A)>, mut commands: SystemCommands) {
    for (entity, a) in &sources {
        commands
            .spawn_desc(ObjectDesc::new(format!("from {entity}")))
            .insert(B(a.0));
    }
}

fn count_b(found: Query<&B>) {
    COUNTED_B.store(found.len(), Ordering::SeqCst);
}

static COUNTED_B: AtomicUsize = AtomicUsize::new(usize::MAX);

#[test]
fn commands_of_a_stage_are_applied_where_it_ends() {
    let mut world = World::new();
    for n in 0..3 {
        let e = world.spawn();
        world.insert(e, A(n)).unwrap();
    }
    let mut schedule = Schedule::new();
    schedule.add_stage("first").unwrap();
    schedule.add_stage("second").unwrap();
    schedule.add_system("first", spawn_one_per_source).unwrap();
    schedule.add_system("first", count_b).unwrap();
    schedule.add_system("second", count_b).unwrap();

    let report = schedule.run(&mut world, &frame(0.0), None);
    assert!(report.is_ok());
    assert_eq!(world.len(), 6);
    let mut bs: Vec<u32> = world.query::<&B>().map(|b| b.0).collect();
    bs.sort_unstable();
    assert_eq!(bs, [0, 1, 2]);
    assert_eq!(
        COUNTED_B.load(Ordering::SeqCst),
        3,
        "the second stage sees what the first one spawned"
    );
}

fn failing_commands(mut commands: SystemCommands) {
    commands.entity(Entity::new(4000, 0)).despawn();
    commands.spawn();
}

#[test]
fn commands_that_fail_are_reported_with_the_name_of_the_system() {
    let mut world = World::new();
    let mut schedule = Schedule::new();
    schedule.add_stage("s").unwrap();
    schedule
        .add_named_system("s", "faulty", failing_commands)
        .unwrap();
    let report = schedule.run(&mut world, &frame(0.0), None);
    assert!(!report.is_ok());
    assert_eq!(report.command_errors().len(), 1);
    assert_eq!(report.command_errors()[0].system, "faulty");
    assert_eq!(report.command_errors()[0].error.index, 0);
    assert_eq!(world.len(), 1, "the command after the failed one still ran");
}

#[test]
fn queues_of_several_systems_are_applied_in_the_order_the_systems_were_added() {
    fn first(mut commands: SystemCommands) {
        commands.spawn_desc(ObjectDesc::new("first"));
    }
    fn second(mut commands: SystemCommands) {
        commands.spawn_desc(ObjectDesc::new("second"));
    }
    fn third(mut commands: SystemCommands) {
        commands.spawn_desc(ObjectDesc::new("third"));
    }
    for with_pool in [false, true] {
        let mut world = World::new();
        let mut schedule = Schedule::new();
        schedule.add_stage("s").unwrap();
        schedule.add_system("s", third).unwrap();
        schedule.add_system("s", first).unwrap();
        schedule.add_system("s", second).unwrap();
        let pool = pool(3);
        let report = schedule.run(&mut world, &frame(0.0), with_pool.then_some(&pool));
        assert!(report.is_ok());
        let names: Vec<String> = world
            .entities()
            .into_iter()
            .map(|e| world.name(e.into()).unwrap().to_owned())
            .collect();
        assert_eq!(
            names,
            ["third", "first", "second"],
            "with_pool = {with_pool}"
        );
    }
}

#[test]
fn closures_can_be_systems_and_carry_state() {
    let seen: Arc<Mutex<Vec<Entity>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let mut world = World::new();
    let entities: Vec<Entity> = (0..4)
        .map(|n| {
            let e = world.spawn();
            world.insert(e, A(n)).unwrap();
            e
        })
        .collect();
    let mut schedule = Schedule::new();
    schedule.add_stage("s").unwrap();
    schedule
        .add_system("s", move |found: Query<Entity>, frame: Frame| {
            assert_eq!(frame.delta_seconds, 0.5);
            sink.lock().unwrap().extend(found.iter());
        })
        .unwrap();
    let _ = schedule.run(&mut world, &frame(0.5), None);
    // The same entities, in the same order, as a query on the world gives.
    assert_eq!(*seen.lock().unwrap(), entities);
    assert_eq!(
        *seen.lock().unwrap(),
        world.query::<Entity>().collect::<Vec<_>>()
    );
}

#[test]
fn a_query_can_be_walked_again_and_read_in_several_ways() {
    let mut world = World::new();
    for n in 0..5 {
        let e = world.spawn();
        world.insert(e, A(n)).unwrap();
        if n % 2 == 0 {
            world.insert(e, B(n)).unwrap();
        }
    }
    static SUMS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    fn walker(mut writers: Query<&mut A>, readers: Query<&B>) {
        assert_eq!((writers.len(), writers.is_empty()), (5, false));
        assert_eq!((readers.len(), readers.is_empty()), (3, false));
        for mut a in writers.iter_mut() {
            a.0 += 10;
        }
        for mut a in &mut writers {
            a.0 += 100;
        }
        let first: u32 = readers.iter().map(|b| b.0).sum();
        let second: u32 = (&readers).into_iter().map(|b| b.0).sum();
        SUMS.lock().unwrap().extend([first, second]);
    }
    let mut schedule = Schedule::new();
    schedule.add_stage("s").unwrap();
    schedule.add_system("s", walker).unwrap();
    let _ = schedule.run(&mut world, &frame(0.0), None);
    assert_eq!(*SUMS.lock().unwrap(), [6, 6]);
    let mut values: Vec<u32> = world.query::<&A>().map(|a| a.0).collect();
    values.sort_unstable();
    assert_eq!(values, [110, 111, 112, 113, 114]);
}

#[test]
fn a_system_whose_queries_match_nothing_gets_empty_queries() {
    fn probe(a: Query<&A>, none: Query<(&A, &B, &C)>) {
        PROBED.store(a.len() * 100 + none.len(), Ordering::SeqCst);
        assert!(none.is_empty());
    }
    static PROBED: AtomicUsize = AtomicUsize::new(usize::MAX);
    let mut world = World::new();
    let e = world.spawn();
    world.insert(e, A(1)).unwrap();
    let mut schedule = Schedule::new();
    schedule.add_stage("s").unwrap();
    schedule.add_system("s", probe).unwrap();
    let _ = schedule.run(&mut world, &frame(0.0), None);
    assert_eq!(PROBED.load(Ordering::SeqCst), 100);
}

// ---------------------------------------------------------------------------------------------------------------
// The same systems with a pool, without one and written out by hand must give the same world.
// ---------------------------------------------------------------------------------------------------------------

fn inc_a(mut q: Query<&mut A>) {
    for mut a in q.iter_mut() {
        a.0 = a.0.wrapping_add(1);
    }
}
fn inc_b(mut q: Query<&mut B>) {
    for mut b in q.iter_mut() {
        b.0 = b.0.wrapping_add(2);
    }
}
fn inc_c(mut q: Query<&mut C>) {
    for mut c in q.iter_mut() {
        c.0 = c.0.wrapping_add(3);
    }
}
fn a_to_b(mut q: Query<(&A, &mut B)>) {
    for (a, mut b) in q.iter_mut() {
        b.0 = b.0.wrapping_add(a.0);
    }
}
fn b_to_c(mut q: Query<(&B, &mut C)>) {
    for (b, mut c) in q.iter_mut() {
        c.0 = c.0.wrapping_add(b.0.wrapping_mul(3));
    }
}
fn c_to_a(mut q: Query<(&C, &mut A), Without<B>>) {
    for (c, mut a) in q.iter_mut() {
        a.0 ^= c.0;
    }
}
fn a_opt_c(mut q: Query<(&mut A, Option<&C>)>) {
    for (mut a, c) in q.iter_mut() {
        a.0 = a.0.wrapping_add(c.map_or(7, |c| c.0));
    }
}

/// The same changes as the systems above, done by hand on the world, in the order of the list.
fn by_hand(world: &mut World, which: &[usize]) {
    for &n in which {
        match n {
            0 => world
                .query_mut::<&mut A>()
                .unwrap()
                .for_each(|mut a| a.0 = a.0.wrapping_add(1)),
            1 => world
                .query_mut::<&mut B>()
                .unwrap()
                .for_each(|mut b| b.0 = b.0.wrapping_add(2)),
            2 => world
                .query_mut::<&mut C>()
                .unwrap()
                .for_each(|mut c| c.0 = c.0.wrapping_add(3)),
            3 => world
                .query_mut::<(&A, &mut B)>()
                .unwrap()
                .for_each(|(a, mut b)| b.0 = b.0.wrapping_add(a.0)),
            4 => world
                .query_mut::<(&B, &mut C)>()
                .unwrap()
                .for_each(|(b, mut c)| c.0 = c.0.wrapping_add(b.0.wrapping_mul(3))),
            5 => world
                .query_filtered_mut::<(&C, &mut A), Without<B>>()
                .unwrap()
                .for_each(|(c, mut a)| a.0 ^= c.0),
            _ => world
                .query_mut::<(&mut A, Option<&C>)>()
                .unwrap()
                .for_each(|(mut a, c)| a.0 = a.0.wrapping_add(c.map_or(7, |c| c.0))),
        }
    }
}

fn add_menu_system(schedule: &mut Schedule, n: usize) {
    let stage = "s";
    match n {
        0 => schedule.add_system(stage, inc_a),
        1 => schedule.add_system(stage, inc_b),
        2 => schedule.add_system(stage, inc_c),
        3 => schedule.add_system(stage, a_to_b),
        4 => schedule.add_system(stage, b_to_c),
        5 => schedule.add_system(stage, c_to_a),
        _ => schedule.add_system(stage, a_opt_c),
    }
    .unwrap();
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

fn random_world(rng: &mut Rng) -> World {
    let mut world = World::new();
    for index in 0..(20 + rng.below(60)) {
        // The same persistent ids in every copy of the world, or the scene data could never be equal.
        let uuid = object_system::ObjectUuid::from_uuid(uuid::Uuid::from_u128(index as u128 + 1));
        let e = world
            .spawn_desc(ObjectDesc::new("").with_uuid(uuid))
            .unwrap();
        let n = rng.next();
        if n & 1 != 0 {
            world.insert(e, A((n >> 8) as u32)).unwrap();
        }
        if n & 2 != 0 {
            world.insert(e, B((n >> 16) as u32)).unwrap();
        }
        if n & 4 != 0 {
            world.insert(e, C((n >> 24) as u32)).unwrap();
        }
    }
    world
}

#[test]
fn a_parallel_run_a_serial_run_and_a_run_by_hand_give_the_same_world() {
    let mut registry = fixture_registry();
    registry.register::<A>().unwrap();
    registry.register::<B>().unwrap();
    registry.register::<C>().unwrap();
    let pool = pool(4);
    let (seeds, frames): (u64, usize) = if cfg!(miri) { (2, 2) } else { (60, 6) };
    for seed in 1..=seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let which: Vec<usize> = (0..(2 + rng.below(7))).map(|_| rng.below(7)).collect();
        let template_seed = rng.next();

        let mut worlds: Vec<World> = (0..3)
            .map(|_| random_world(&mut Rng(template_seed | 1)))
            .collect();
        let mut serial_schedule = Schedule::new();
        let mut parallel_schedule = Schedule::new();
        serial_schedule.add_stage("s").unwrap();
        parallel_schedule.add_stage("s").unwrap();
        for &n in &which {
            add_menu_system(&mut serial_schedule, n);
            add_menu_system(&mut parallel_schedule, n);
        }
        let mut context = FrameContext::default();
        for _ in 0..frames {
            context = context.next(0.016);
            let [by_hand_world, serial_world, parallel_world] = &mut worlds[..] else {
                unreachable!()
            };
            by_hand(by_hand_world, &which);
            let report = serial_schedule.run(serial_world, &context, None);
            assert!(report.is_ok());
            let report = parallel_schedule.run(parallel_world, &context, Some(&pool));
            assert!(report.is_ok());
        }
        let expected = capture(&worlds[0], &registry).unwrap();
        // `assert!` and not `assert_eq!`: a difference would print two whole worlds.
        assert!(
            capture(&worlds[1], &registry).unwrap() == expected,
            "seed {seed}: serial run differs from the run by hand, systems {which:?}"
        );
        assert!(
            capture(&worlds[2], &registry).unwrap() == expected,
            "seed {seed}: parallel run differs from the run by hand, systems {which:?}"
        );
        worlds[1].check_integrity().unwrap();
        worlds[2].check_integrity().unwrap();
    }
}

#[test]
fn a_pool_without_threads_works_too() {
    let mut world = World::new();
    let e = world.spawn();
    world.insert(e, A(1)).unwrap();
    world.insert(e, B(1)).unwrap();
    let mut schedule = Schedule::new();
    schedule.add_stage("s").unwrap();
    schedule.add_system("s", inc_a).unwrap();
    schedule.add_system("s", inc_b).unwrap();
    let pool = pool(0);
    let report = schedule.run(&mut world, &frame(0.0), Some(&pool));
    assert_eq!(report.stages()[0].waves, 1);
    assert_eq!(
        (world.get::<A>(e).unwrap().0, world.get::<B>(e).unwrap().0),
        (2, 3)
    );
}

#[test]
fn the_world_runs_its_schedule_on_the_pool_it_was_given() {
    let mut world = World::new();
    world.set_thread_pool(Some(Arc::new(pool(2))));
    world.schedule_mut().add_stage("s").unwrap();
    world.schedule_mut().add_system("s", inc_a).unwrap();
    world.schedule_mut().add_system("s", inc_b).unwrap();
    let e = world.spawn();
    world.insert(e, A(0)).unwrap();
    world.insert(e, B(0)).unwrap();
    for _ in 0..3 {
        world.update(&frame(0.1)).unwrap();
    }
    assert_eq!(
        (world.get::<A>(e).unwrap().0, world.get::<B>(e).unwrap().0),
        (3, 6)
    );
    assert_eq!(world.schedule().system_count(), 2);
    fn is_send<T: Send>(_: &T) {}
    is_send(&world);
}
