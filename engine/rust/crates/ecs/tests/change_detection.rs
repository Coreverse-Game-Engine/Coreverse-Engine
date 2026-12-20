//! Change detection: ticks on components and resources, the `Added` / `Changed` filters, `Ref` and `Mut`, systems'
//! own last runs, and a random comparison against a model.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use ecs::{
    Added, Changed, Entity, Mut, Query, Ref, Res, ResMut, Schedule, Tick, With, Without, World,
};
use object_system::FrameContext;
use reflection::Reflect;
use threading::{PoolConfig, ThreadPool, WorkerCount};

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_change_tests::A")]
struct A(i32);

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_change_tests::B")]
struct B(i32);

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_change_tests::C")]
struct C(i32);

fn frame() -> FrameContext {
    FrameContext::default().next(0.0)
}

fn pool(workers: usize) -> ThreadPool {
    ThreadPool::new(PoolConfig::new().with_workers(WorkerCount::Exact(workers))).unwrap()
}

fn entities_with(world: &World, since: Tick) -> (Vec<Entity>, Vec<Entity>) {
    let mut changed: Vec<Entity> = world
        .query_filtered_since::<Entity, Changed<A>>(since)
        .collect();
    let mut added: Vec<Entity> = world
        .query_filtered_since::<Entity, Added<A>>(since)
        .collect();
    changed.sort_by_key(|entity| entity.index());
    added.sort_by_key(|entity| entity.index());
    (changed, added)
}

fn spawn_a(world: &mut World, value: i32) -> Entity {
    let entity = world.spawn();
    world.insert(entity, A(value)).unwrap();
    entity
}

#[test]
fn adding_and_changing_are_told_apart_since_a_checkpoint() {
    let mut world = World::new();
    let old = spawn_a(&mut world, 1);
    let touched = spawn_a(&mut world, 2);
    let mark = world.checkpoint();
    world.get_mut::<A>(touched).unwrap().0 = 20;
    let new = spawn_a(&mut world, 3);
    let (changed, added) = entities_with(&world, mark);
    assert_eq!(changed, [touched, new]);
    assert_eq!(added, [new]);
    // Since the very beginning everything counts as added and changed.
    let (changed, added) = entities_with(&world, Tick::ZERO);
    assert_eq!((changed.len(), added.len()), (3, 3));
    assert!(changed.contains(&old));
    // A later checkpoint starts again.
    let later = world.checkpoint();
    assert_eq!(entities_with(&world, later), (vec![], vec![]));
}

#[test]
fn a_mutable_query_marks_only_the_rows_it_writes() {
    let mut world = World::new();
    let all: Vec<Entity> = (0..6).map(|index| spawn_a(&mut world, index)).collect();
    let mark = world.checkpoint();
    for (index, mut a) in world.query_mut::<&mut A>().unwrap().enumerate() {
        if index % 3 == 0 {
            a.0 += 100;
        } else {
            // Read through the Mut: no change.
            let _ = a.0;
        }
    }
    let (changed, added) = entities_with(&world, mark);
    assert_eq!(changed, [all[0], all[3]]);
    assert!(added.is_empty());
}

#[test]
fn mut_knows_and_can_be_told() {
    let mut world = World::new();
    let entity = spawn_a(&mut world, 1);
    let mark = world.checkpoint();
    {
        let mut a = world.entity_query_mut::<&mut A>(entity).unwrap().unwrap();
        // Compared with the beginning of time everything is new; this query compares with tick zero.
        assert!(a.is_added() && a.is_changed());
        // Bypassing leaves no mark.
        a.bypass_change_detection().0 = 5;
    }
    assert_eq!(entities_with(&world, mark), (vec![], vec![]));
    assert_eq!(world.get::<A>(entity).unwrap().0, 5);
    // Marking without writing.
    world
        .entity_query_mut::<&mut A>(entity)
        .unwrap()
        .unwrap()
        .set_changed();
    assert_eq!(entities_with(&world, mark).0, [entity]);
    // `into_inner` is a change.
    let again = world.checkpoint();
    let inner = world
        .entity_query_mut::<&mut A>(entity)
        .unwrap()
        .unwrap()
        .into_inner();
    inner.0 = 9;
    assert_eq!(entities_with(&world, again).0, [entity]);
}

#[test]
fn ref_reports_ticks_of_the_value_in_hand() {
    let mut world = World::new();
    let first = spawn_a(&mut world, 1);
    let mark = world.checkpoint();
    let second = spawn_a(&mut world, 2);
    world.get_mut::<A>(first).unwrap().0 = 10;
    let mut seen = HashMap::new();
    for (entity, a) in world.query::<(Entity, Ref<A>)>() {
        seen.insert(entity, (a.added() > mark, a.last_changed() > mark, a.0));
    }
    assert_eq!(seen[&first], (false, true, 10));
    assert_eq!(seen[&second], (true, true, 2));
    // Against tick zero (what a plain world query uses) everything is new.
    assert!(
        world
            .query::<Ref<A>>()
            .all(|a| a.is_added() && a.is_changed())
    );
}

#[test]
fn moving_between_archetypes_keeps_the_ticks_of_what_stays() {
    let mut world = World::new();
    let entity = spawn_a(&mut world, 1);
    let other = spawn_a(&mut world, 2);
    let mark = world.checkpoint();
    world.insert(entity, B(1)).unwrap();
    // `A` did not change, `B` was added; the entity that took its row did not change either.
    assert_eq!(entities_with(&world, mark), (vec![], vec![]));
    let new_b: Vec<Entity> = world
        .query_filtered_since::<Entity, Added<B>>(mark)
        .collect();
    assert_eq!(new_b, [entity]);
    world.remove::<B>(entity).unwrap();
    assert_eq!(entities_with(&world, mark), (vec![], vec![]));
    let _ = other;
    world.check_integrity().unwrap();
}

#[test]
fn filters_combine_with_the_other_filters() {
    let mut world = World::new();
    let both = spawn_a(&mut world, 1);
    world.insert(both, B(1)).unwrap();
    let only_a = spawn_a(&mut world, 2);
    let mark = world.checkpoint();
    world.get_mut::<A>(both).unwrap().0 += 1;
    world.get_mut::<A>(only_a).unwrap().0 += 1;
    let with_b: Vec<Entity> = world
        .query_filtered_since::<Entity, (Changed<A>, With<B>)>(mark)
        .collect();
    let without_b: Vec<Entity> = world
        .query_filtered_since::<Entity, (Changed<A>, Without<B>)>(mark)
        .collect();
    assert_eq!((with_b, without_b), (vec![both], vec![only_a]));
    // Two row filters on different types.
    world.get_mut::<B>(both).unwrap().0 += 1;
    let both_changed: Vec<Entity> = world
        .query_filtered_since::<Entity, (Changed<A>, Changed<B>)>(mark)
        .collect();
    assert_eq!(both_changed, [both]);
}

#[test]
fn a_changed_filter_on_the_type_that_is_written_is_allowed() {
    let mut world = World::new();
    let first = spawn_a(&mut world, 1);
    let second = spawn_a(&mut world, 2);
    let mark = world.checkpoint();
    world.get_mut::<A>(second).unwrap().0 = 22;
    let mut visited = Vec::new();
    for mut a in world
        .query_filtered_mut_since::<&mut A, Changed<A>>(mark)
        .unwrap()
    {
        visited.push(a.0);
        a.0 += 1;
    }
    assert_eq!(visited, [22]);
    assert_eq!(world.get::<A>(second).unwrap().0, 23);
    assert_eq!(world.get::<A>(first).unwrap().0, 1);
}

// In systems.

#[derive(Debug, Default)]
struct Seen(Vec<(&'static str, Vec<i32>)>);

fn watcher(name: &'static str) -> impl FnMut(Query<&A, Changed<A>>, ResMut<Seen>) + Send + 'static {
    move |changed, mut seen| {
        let mut values: Vec<i32> = changed.iter().map(|a| a.0).collect();
        values.sort_unstable();
        seen.0.push((name, values));
    }
}

#[test]
fn the_first_run_of_a_system_sees_everything_as_new() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    spawn_a(&mut world, 1);
    spawn_a(&mut world, 2);
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    schedule.add_system("update", watcher("w")).unwrap();
    for _ in 0..3 {
        assert!(schedule.run(&mut world, &frame(), None).is_ok());
    }
    let seen = &world.resource::<Seen>().unwrap().0;
    assert_eq!(seen[0], ("w", vec![1, 2]));
    assert!(seen[1].1.is_empty() && seen[2].1.is_empty());
}

#[test]
fn a_reader_after_a_writer_sees_the_change_in_the_same_frame_and_once() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    let entity = spawn_a(&mut world, 0);
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    schedule
        .add_system(
            "update",
            |mut writers: Query<&mut A>, mut seen: ResMut<Seen>| {
                for mut a in &mut writers {
                    a.0 += 1;
                }
                seen.0.push(("writer", vec![]));
            },
        )
        .unwrap();
    schedule.add_system("update", watcher("late")).unwrap();
    for _ in 0..3 {
        assert!(schedule.run(&mut world, &frame(), None).is_ok());
    }
    let late: Vec<Vec<i32>> = world
        .resource::<Seen>()
        .unwrap()
        .0
        .iter()
        .filter(|(name, _)| *name == "late")
        .map(|(_, values)| values.clone())
        .collect();
    // The writer runs first every frame, so the reader sees each new value once, in its own frame.
    assert_eq!(late, [vec![1], vec![2], vec![3]]);
    assert_eq!(world.get::<A>(entity).unwrap().0, 3);
}

#[test]
fn a_reader_before_a_writer_sees_the_change_in_the_next_frame_and_once() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    spawn_a(&mut world, 0);
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    schedule.add_system("update", watcher("early")).unwrap();
    schedule
        .add_system("update", |mut writers: Query<&mut A>| {
            for mut a in &mut writers {
                a.0 += 1;
            }
        })
        .unwrap();
    for _ in 0..3 {
        assert!(schedule.run(&mut world, &frame(), None).is_ok());
    }
    let early: Vec<Vec<i32>> = world
        .resource::<Seen>()
        .unwrap()
        .0
        .iter()
        .map(|(_, values)| values.clone())
        .collect();
    // Frame 1: the entity is new (0). The writer then makes it 1, seen in frame 2, and so on.
    assert_eq!(early, [vec![0], vec![1], vec![2]]);
}

#[test]
fn a_system_does_not_see_its_own_changes_but_sees_the_worlds() {
    let mut world = World::new();
    world.insert_resource(Seen::default());
    let entity = spawn_a(&mut world, 0);
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    schedule
        .add_system(
            "update",
            |mut both: Query<&mut A, Changed<A>>, mut seen: ResMut<Seen>| {
                let mut count = 0;
                for mut a in &mut both {
                    a.0 += 1;
                    count += 1;
                }
                seen.0.push(("self", vec![count]));
            },
        )
        .unwrap();
    assert!(schedule.run(&mut world, &frame(), None).is_ok()); // new: visited, changes it
    assert!(schedule.run(&mut world, &frame(), None).is_ok()); // its own change is not news
    world.get_mut::<A>(entity).unwrap().0 = 50; // the world's change is
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    let counts: Vec<i32> = world
        .resource::<Seen>()
        .unwrap()
        .0
        .iter()
        .map(|(_, values)| values[0])
        .collect();
    assert_eq!(counts, [1, 0, 1]);
}

#[test]
fn queries_with_row_filters_know_their_length() {
    let mut world = World::new();
    let entities: Vec<Entity> = (0..5).map(|index| spawn_a(&mut world, index)).collect();
    let lens = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&lens);
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    schedule
        .add_system("update", move |q: Query<&A, Changed<A>>| {
            sink.lock().unwrap().push((q.len(), q.is_empty()));
        })
        .unwrap();
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    world.get_mut::<A>(entities[1]).unwrap().0 = 9;
    world.get_mut::<A>(entities[4]).unwrap().0 = 9;
    assert!(schedule.run(&mut world, &frame(), None).is_ok());
    assert_eq!(*lens.lock().unwrap(), [(5, false), (0, true), (2, false)]);
}

#[test]
fn a_change_filter_reads_the_column_so_it_conflicts_with_a_writer_only() {
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    schedule
        .add_named_system("update", "watch", |_: Query<Entity, Changed<A>>| {})
        .unwrap();
    schedule
        .add_named_system("update", "read", |_: Query<&A>| {})
        .unwrap();
    schedule
        .add_named_system("update", "write", |_: Query<&mut A>| {})
        .unwrap();
    schedule
        .add_named_system("update", "other", |_: Query<&mut B>| {})
        .unwrap();
    assert_eq!(
        schedule.waves("update").unwrap(),
        vec![vec!["watch", "read", "other"], vec!["write"]]
    );
}

#[test]
fn a_pool_gives_the_same_changes_as_no_pool() {
    let run = |pool: Option<&ThreadPool>| {
        let mut world = World::new();
        world.insert_resource(Seen::default());
        for index in 0..30 {
            let entity = spawn_a(&mut world, index);
            if index % 2 == 0 {
                world.insert(entity, B(index)).unwrap();
            }
        }
        let mut schedule = Schedule::new();
        schedule.add_stage("update").unwrap();
        schedule
            .add_system("update", |mut q: Query<(&mut A, &B)>| {
                for (mut a, b) in &mut q {
                    if b.0 % 4 == 0 {
                        a.0 += 1000;
                    }
                }
            })
            .unwrap();
        schedule.add_system("update", watcher("a")).unwrap();
        schedule
            .add_system("update", |mut q: Query<&mut B, Changed<B>>| {
                for mut b in &mut q {
                    b.0 += 1;
                }
            })
            .unwrap();
        for _ in 0..4 {
            assert!(schedule.run(&mut world, &frame(), pool).is_ok());
        }
        std::mem::take(&mut world.resource_mut::<Seen>().unwrap().0)
    };
    let reference = run(None);
    for workers in [1, 4] {
        let pool = pool(workers);
        for _ in 0..(if cfg!(miri) { 1 } else { 10 }) {
            assert_eq!(run(Some(&pool)), reference, "workers = {workers}");
        }
    }
}

// Resources.

#[derive(Debug, Default)]
struct Score(u32);

#[test]
fn resources_know_when_they_were_added_and_changed() {
    let mut world = World::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&log);
    let mut schedule = Schedule::new();
    schedule.add_stage("update").unwrap();
    schedule
        .add_system("update", move |score: Res<Score>| {
            sink.lock()
                .unwrap()
                .push((score.is_added(), score.is_changed()));
        })
        .unwrap();
    let late = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&late);
    schedule
        .add_system(
            "update",
            move |mut score: ResMut<Score>, frame: ecs::Frame| {
                let _ = frame;
                sink.lock()
                    .unwrap()
                    .push((score.is_added(), score.is_changed()));
                if score.0 < 2 {
                    score.0 += 1;
                } else {
                    // Looking is not changing.
                    let _ = score.0;
                }
            },
        )
        .unwrap();
    world.insert_resource(Score(0));
    for _ in 0..4 {
        assert!(schedule.run(&mut world, &frame(), None).is_ok());
    }
    // The reader runs first, then the writer which changes the score in frames 1 and 2 (to 1 and 2).
    assert_eq!(
        *log.lock().unwrap(),
        [(true, true), (false, true), (false, true), (false, false)]
    );
    // The writer does not see its own change as news.
    assert_eq!(
        *late.lock().unwrap(),
        [(true, true), (false, false), (false, false), (false, false)]
    );
}

#[test]
fn the_worlds_own_resource_calls_mark_changes() {
    let mut world = World::new();
    let start = world.checkpoint();
    assert!(!world.is_resource_changed::<Score>(start));
    world.insert_resource(Score(1));
    assert!(world.is_resource_changed::<Score>(start));
    let mark = world.checkpoint();
    assert!(!world.is_resource_changed::<Score>(mark));
    let _ = world.resource::<Score>();
    assert!(!world.is_resource_changed::<Score>(mark));
    world.resource_mut::<Score>().unwrap().0 = 5;
    assert!(world.is_resource_changed::<Score>(mark));
    let after = world.checkpoint();
    // Replacing is a change.
    assert_eq!(
        world.insert_resource(Score(7)).map(|score| score.0),
        Some(5)
    );
    assert!(world.is_resource_changed::<Score>(after));
}

// A random sequence of operations against a model that has no ticks, only a count of operations.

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

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Kind {
    A,
    B,
    C,
}

const KINDS: [Kind; 3] = [Kind::A, Kind::B, Kind::C];

/// For each entity and type: the step at which it was added and the step at which it last changed.
type Model = HashMap<(Entity, Kind), (u64, u64)>;

fn insert_kind(world: &mut World, entity: Entity, kind: Kind) {
    match kind {
        Kind::A => world.insert(entity, A(0)).unwrap(),
        Kind::B => world.insert(entity, B(0)).unwrap(),
        Kind::C => world.insert(entity, C(0)).unwrap(),
    }
}

fn remove_kind(world: &mut World, entity: Entity, kind: Kind) {
    match kind {
        Kind::A => world.remove::<A>(entity).unwrap(),
        Kind::B => world.remove::<B>(entity).unwrap(),
        Kind::C => world.remove::<C>(entity).unwrap(),
    }
}

fn has_kind(world: &World, entity: Entity, kind: Kind) -> bool {
    match kind {
        Kind::A => world.has::<A>(entity).unwrap(),
        Kind::B => world.has::<B>(entity).unwrap(),
        Kind::C => world.has::<C>(entity).unwrap(),
    }
}

fn modify_kind(world: &mut World, entity: Entity, kind: Kind, how: usize) -> bool {
    // Returns whether the change is recorded.
    macro_rules! go {
        ($t:ty) => {
            match how {
                0 => {
                    world.get_mut::<$t>(entity).unwrap().0 += 1;
                    true
                }
                1 => {
                    let mut item = world.entity_query_mut::<&mut $t>(entity).unwrap().unwrap();
                    item.0 += 1;
                    true
                }
                2 => {
                    let mut item = world.entity_query_mut::<&mut $t>(entity).unwrap().unwrap();
                    item.bypass_change_detection().0 += 1;
                    false
                }
                _ => {
                    // Only looking, through a Mut.
                    let item = world.entity_query_mut::<&mut $t>(entity).unwrap().unwrap();
                    let _ = item.0;
                    false
                }
            }
        };
    }
    match kind {
        Kind::A => go!(A),
        Kind::B => go!(B),
        Kind::C => go!(C),
    }
}

fn query_since(world: &World, kind: Kind, since: Tick, added: bool) -> HashSet<Entity> {
    macro_rules! ask {
        ($t:ty) => {
            if added {
                world
                    .query_filtered_since::<Entity, Added<$t>>(since)
                    .collect()
            } else {
                world
                    .query_filtered_since::<Entity, Changed<$t>>(since)
                    .collect()
            }
        };
    }
    match kind {
        Kind::A => ask!(A),
        Kind::B => ask!(B),
        Kind::C => ask!(C),
    }
}

#[test]
fn random_operations_agree_with_a_model_of_what_changed() {
    for seed in 1..=(if cfg!(miri) { 2_u64 } else { 25 }) {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut world = World::new();
        let mut model: Model = HashMap::new();
        let mut alive: Vec<Entity> = Vec::new();
        let mut step: u64 = 0;
        let mut marks: Vec<(Tick, u64)> = Vec::new();
        for _ in 0..(if cfg!(miri) { 40 } else { 300 }) {
            step += 1;
            match rng.below(8) {
                0 | 1 => {
                    let entity = world.spawn();
                    alive.push(entity);
                    for kind in KINDS {
                        if rng.below(2) == 0 {
                            insert_kind(&mut world, entity, kind);
                            model.insert((entity, kind), (step, step));
                        }
                    }
                }
                2 if !alive.is_empty() => {
                    let entity = alive[rng.below(alive.len())];
                    let kind = KINDS[rng.below(3)];
                    if !has_kind(&world, entity, kind) {
                        insert_kind(&mut world, entity, kind);
                        model.insert((entity, kind), (step, step));
                    }
                }
                3 if !alive.is_empty() => {
                    let entity = alive[rng.below(alive.len())];
                    let kind = KINDS[rng.below(3)];
                    if has_kind(&world, entity, kind) {
                        remove_kind(&mut world, entity, kind);
                        model.remove(&(entity, kind));
                    }
                }
                4 if !alive.is_empty() => {
                    let index = rng.below(alive.len());
                    let entity = alive.swap_remove(index);
                    world.despawn(entity).unwrap();
                    model.retain(|(other, _), _| *other != entity);
                }
                5 => marks.push((world.checkpoint(), step)),
                _ if !alive.is_empty() => {
                    let entity = alive[rng.below(alive.len())];
                    let kind = KINDS[rng.below(3)];
                    if has_kind(&world, entity, kind) {
                        let how = rng.below(4);
                        if modify_kind(&mut world, entity, kind, how) {
                            model.get_mut(&(entity, kind)).unwrap().1 = step;
                        }
                    }
                }
                _ => {}
            }
            if step.is_multiple_of(10) {
                check(&world, &model, &marks, seed);
            }
        }
        check(&world, &model, &marks, seed);
        world.check_integrity().unwrap();
    }
}

fn check(world: &World, model: &Model, marks: &[(Tick, u64)], seed: u64) {
    for &(tick, at) in marks {
        for kind in KINDS {
            for added in [false, true] {
                let expected: HashSet<Entity> = model
                    .iter()
                    .filter(|((_, other), (added_at, changed_at))| {
                        *other == kind
                            && if added {
                                *added_at > at
                            } else {
                                *changed_at > at
                            }
                    })
                    .map(|((entity, _), _)| *entity)
                    .collect();
                let got = query_since(world, kind, tick, added);
                assert_eq!(got, expected, "seed {seed}, {kind:?}, added = {added}");
            }
        }
    }
}

#[test]
fn mut_is_a_plain_wrapper_for_callers() {
    // `Mut` and `Ref` can be named in signatures.
    fn bump(mut value: Mut<A>) {
        value.0 += 1;
    }
    let mut world = World::new();
    let entity = spawn_a(&mut world, 1);
    bump(world.entity_query_mut::<&mut A>(entity).unwrap().unwrap());
    assert_eq!(world.get::<A>(entity).unwrap().0, 2);
}
