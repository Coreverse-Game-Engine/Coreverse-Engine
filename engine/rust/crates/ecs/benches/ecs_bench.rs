//! Criterion benchmarks for the `ecs` crate: building a world, iterating queries (and what `Mut` and the change
//! filters add), running a schedule with and without a pool, deferred commands, events, scene save and load against
//! the generic `capture` / `apply`, and transform propagation (full against incremental).
//!
//! Run with `cargo bench -p ecs` (a few minutes) or pick a group, for example `cargo bench -p ecs -- query`. Add
//! `--quick` for a fast, rough pass.
//!
//! How to read the numbers:
//!
//! * They depend on the machine, the OS scheduler and what else runs; read them as **ratios between benchmarks of
//!   one run**, not as absolute figures.
//! * Sizes are the number of entities in the world (`10k`, `100k`). Setup that is not what a group measures happens
//!   outside the timed part (`iter_batched`), so the figure is the operation.
//! * The pool groups use a pool of up to four workers (fewer on a smaller machine); on a one-core machine they say
//!   nothing about scaling.
//! * Every input goes through `black_box` or the result is returned to criterion so the optimizer cannot fold the
//!   work away.
#![allow(missing_docs)]

use std::hint::black_box;
use std::sync::Arc;

use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use ecs::{
    Added, Changed, Entity, EventReader, EventWriter, Query, ResMut, Schedule, SystemCommands,
    World,
};
use math::Vec3;
use object_system::conformance::{Health, Label, Marker, fixture_registry, register_fixtures};
use object_system::data::{apply, capture};
use object_system::{FrameContext, ObjectDesc, Transform};
use reflection::Reflect;
use threading::{PoolConfig, ThreadPool, WorkerCount};

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_bench::Position")]
struct Position(f32, f32, f32);

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_bench::Velocity")]
struct Velocity(f32, f32, f32);

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_bench::Mass")]
struct Mass(f32);

#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(name = "ecs_bench::Tag")]
struct Tag;

fn frame() -> FrameContext {
    FrameContext::default().next(0.016)
}

fn pool(workers: usize) -> Arc<ThreadPool> {
    Arc::new(ThreadPool::new(PoolConfig::new().with_workers(WorkerCount::Exact(workers))).unwrap())
}

fn max_workers() -> usize {
    std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4)
}

/// `count` entities with a `Position`, a `Velocity` and a `Mass`.
fn bodies(count: usize) -> World {
    let mut world = World::new();
    for index in 0..count {
        let entity = world.spawn();
        let value = index as f32;
        world.insert(entity, Position(value, 0.0, 0.0)).unwrap();
        world.insert(entity, Velocity(1.0, 0.5, 0.25)).unwrap();
        world.insert(entity, Mass(1.0 + value % 3.0)).unwrap();
    }
    world
}

fn building(c: &mut Criterion) {
    let mut group = c.benchmark_group("world");
    for count in [10_000_usize, 100_000] {
        group.throughput(Throughput::Elements(count as u64));
        group.bench_function(BenchmarkId::new("spawn", count), |b| {
            b.iter_batched(
                World::new,
                |mut world| {
                    for _ in 0..count {
                        black_box(world.spawn());
                    }
                    world
                },
                BatchSize::LargeInput,
            );
        });
        group.bench_function(BenchmarkId::new("spawn_and_insert_3", count), |b| {
            b.iter_batched(
                World::new,
                |world| fill(world, count),
                BatchSize::LargeInput,
            );
        });
        group.bench_function(BenchmarkId::new("despawn_many", count), |b| {
            b.iter_batched(
                || bodies(count),
                |mut world| {
                    let all: Vec<Entity> = world.entities();
                    world.despawn_many(&all).unwrap();
                    world
                },
                BatchSize::LargeInput,
            );
        });
        group.bench_function(BenchmarkId::new("despawn_all", count), |b| {
            b.iter_batched(
                || bodies(count),
                |mut world| {
                    let all: Vec<Entity> = world.entities();
                    for entity in all {
                        world.despawn(entity).unwrap();
                    }
                    world
                },
                BatchSize::LargeInput,
            );
        });
    }
    group.finish();
}

fn fill(mut world: World, count: usize) -> World {
    for index in 0..count {
        let entity = world.spawn();
        let value = index as f32;
        world.insert(entity, Position(value, 0.0, 0.0)).unwrap();
        world.insert(entity, Velocity(1.0, 0.5, 0.25)).unwrap();
        world.insert(entity, Mass(1.0)).unwrap();
    }
    world
}

fn archetype_moves(c: &mut Criterion) {
    let mut group = c.benchmark_group("archetype_move");
    let count = 50_000_usize;
    group.throughput(Throughput::Elements(count as u64));
    group.bench_function("insert_one_component", |b| {
        b.iter_batched(
            || bodies(count),
            |mut world| {
                let all = world.entities();
                for entity in all {
                    world.insert(entity, Tag).unwrap();
                }
                world
            },
            BatchSize::LargeInput,
        );
    });
    group.bench_function("insert_then_remove", |b| {
        b.iter_batched(
            || bodies(count),
            |mut world| {
                let all = world.entities();
                for &entity in &all {
                    world.insert(entity, Tag).unwrap();
                }
                for &entity in &all {
                    world.remove::<Tag>(entity).unwrap();
                }
                world
            },
            BatchSize::LargeInput,
        );
    });
    group.finish();
}

fn queries(c: &mut Criterion) {
    let mut group = c.benchmark_group("query");
    for count in [10_000_usize, 100_000] {
        group.throughput(Throughput::Elements(count as u64));
        let mut world = bodies(count);
        group.bench_function(BenchmarkId::new("read_1", count), |b| {
            b.iter(|| world.query::<&Position>().map(|p| p.0).sum::<f32>());
        });
        group.bench_function(BenchmarkId::new("read_3", count), |b| {
            b.iter(|| {
                world
                    .query::<(&Position, &Velocity, &Mass)>()
                    .map(|(p, v, m)| (p.0 + v.0) * m.0)
                    .sum::<f32>()
            });
        });
        group.bench_function(BenchmarkId::new("write_1_through_mut", count), |b| {
            b.iter(|| {
                for mut p in world.query_mut::<&mut Position>().unwrap() {
                    p.0 += 1.0;
                }
            });
        });
        group.bench_function(BenchmarkId::new("write_2_read_1", count), |b| {
            b.iter(|| {
                for (mut p, v, m) in world
                    .query_mut::<(&mut Position, &Velocity, &Mass)>()
                    .unwrap()
                {
                    p.0 += v.0 / m.0;
                }
            });
        });
        group.bench_function(BenchmarkId::new("entity_and_read", count), |b| {
            b.iter(|| {
                world
                    .query::<(Entity, &Position)>()
                    .map(|(e, p)| e.index() as f32 + p.0)
                    .sum::<f32>()
            });
        });
    }
    group.finish();
}

fn change_filters(c: &mut Criterion) {
    let mut group = c.benchmark_group("change_detection");
    let count = 100_000_usize;
    group.throughput(Throughput::Elements(count as u64));
    let mut world = bodies(count);
    let all: Vec<Entity> = world.entities();
    // Everything is old, then a fraction is changed.
    for (label, every) in [
        ("1_percent", 100_usize),
        ("10_percent", 10),
        ("100_percent", 1),
    ] {
        let mark = world.checkpoint();
        for entity in all.iter().step_by(every) {
            world.get_mut::<Position>(*entity).unwrap().0 += 1.0;
        }
        group.bench_function(BenchmarkId::new("changed_filter_count", label), |b| {
            b.iter(|| {
                black_box(
                    world
                        .query_filtered_since::<&Position, Changed<Position>>(mark)
                        .count(),
                )
            });
        });
    }
    let mark = world.checkpoint();
    group.bench_function("changed_filter_nothing_changed", |b| {
        b.iter(|| {
            black_box(
                world
                    .query_filtered_since::<&Position, Changed<Position>>(mark)
                    .count(),
            )
        });
    });
    group.bench_function("added_filter_nothing_added", |b| {
        b.iter(|| {
            black_box(
                world
                    .query_filtered_since::<Entity, Added<Position>>(mark)
                    .count(),
            )
        });
    });
    // What recording costs on the write path: `Mut` against writing through `bypass_change_detection`.
    group.bench_function("write_recording", |b| {
        b.iter(|| {
            for mut p in world.query_mut::<&mut Position>().unwrap() {
                p.1 += 1.0;
            }
        });
    });
    group.bench_function("write_bypassing", |b| {
        b.iter(|| {
            for mut p in world.query_mut::<&mut Position>().unwrap() {
                p.bypass_change_detection().1 += 1.0;
            }
        });
    });
    group.finish();
}

fn run_schedule(world: &mut World, schedule: &mut Schedule, pool: Option<&ThreadPool>) {
    let report = schedule.run(world, &frame(), pool);
    black_box(report.is_ok());
}

fn schedules(c: &mut Criterion) {
    let mut group = c.benchmark_group("schedule");

    // The cost of the machinery: many systems that do nothing.
    for systems in [1_usize, 10, 100] {
        let mut world = bodies(10);
        let mut schedule = Schedule::new();
        schedule.add_stage("update").unwrap();
        for index in 0..systems {
            // Alternating components, so that half of the systems can share a wave.
            if index % 2 == 0 {
                schedule
                    .add_system("update", |q: Query<&Position>| {
                        black_box(q.len());
                    })
                    .unwrap();
            } else {
                schedule
                    .add_system("update", |mut q: Query<&mut Velocity>| {
                        for mut v in &mut q {
                            v.0 += 0.0;
                        }
                    })
                    .unwrap();
            }
        }
        group.bench_function(BenchmarkId::new("empty_systems_no_pool", systems), |b| {
            b.iter(|| run_schedule(&mut world, &mut schedule, None));
        });
    }

    // Real work: independent systems over a lot of entities, with and without a pool.
    let count = 100_000_usize;
    group.throughput(Throughput::Elements(count as u64));
    let build = |count: usize| {
        let world = bodies(count);
        let mut schedule = Schedule::new();
        schedule.add_stage("update").unwrap();
        // Three systems on different components: they can run at the same time.
        schedule
            .add_system("update", |mut q: Query<&mut Position>| {
                for mut p in &mut q {
                    p.0 = (p.0 * 1.0001).sin();
                }
            })
            .unwrap();
        schedule
            .add_system("update", |mut q: Query<&mut Velocity>| {
                for mut v in &mut q {
                    v.1 = (v.1 + 0.1).cos();
                }
            })
            .unwrap();
        schedule
            .add_system("update", |mut q: Query<&mut Mass>| {
                for mut m in &mut q {
                    m.0 = (m.0 * 0.5).sqrt() + 1.0;
                }
            })
            .unwrap();
        (world, schedule)
    };
    let (mut world, mut schedule) = build(count);
    group.bench_function("three_independent_systems/no_pool", |b| {
        b.iter(|| run_schedule(&mut world, &mut schedule, None));
    });
    let mut workers = 1;
    while workers <= max_workers() {
        let threads = pool(workers);
        let (mut world, mut schedule) = build(count);
        group.bench_function(
            BenchmarkId::new("three_independent_systems/pool", workers),
            |b| b.iter(|| run_schedule(&mut world, &mut schedule, Some(&threads))),
        );
        workers *= 2;
    }
    group.finish();
}

fn commands(c: &mut Criterion) {
    let mut group = c.benchmark_group("commands");
    let count = 10_000_usize;
    group.throughput(Throughput::Elements(count as u64));
    group.bench_function("spawn_with_two_components", |b| {
        b.iter_batched(
            || {
                let world = World::new();
                let mut schedule = Schedule::new();
                schedule.add_stage("update").unwrap();
                schedule
                    .add_system("update", move |mut commands: SystemCommands| {
                        for index in 0..count {
                            let mut spawn = commands.spawn();
                            spawn.insert(Position(index as f32, 0.0, 0.0));
                            spawn.insert(Velocity(1.0, 0.0, 0.0));
                        }
                    })
                    .unwrap();
                (world, schedule)
            },
            |(mut world, mut schedule)| {
                run_schedule(&mut world, &mut schedule, None);
                world
            },
            BatchSize::LargeInput,
        );
    });
    group.bench_function("despawn_all", |b| {
        b.iter_batched(
            || {
                let world = bodies(count);
                let mut schedule = Schedule::new();
                schedule.add_stage("update").unwrap();
                schedule
                    .add_system(
                        "update",
                        |q: Query<Entity, ecs::With<Position>>, mut commands: SystemCommands| {
                            for entity in &q {
                                commands.entity(entity).despawn();
                            }
                        },
                    )
                    .unwrap();
                (world, schedule)
            },
            |(mut world, mut schedule)| {
                run_schedule(&mut world, &mut schedule, None);
                world
            },
            BatchSize::LargeInput,
        );
    });
    group.finish();
}

#[derive(Clone, Debug)]
struct Ping(u32);

fn events(c: &mut Criterion) {
    let mut group = c.benchmark_group("events");
    let count = 10_000_usize;
    group.throughput(Throughput::Elements(count as u64));
    // The floor: events that are a counter, sent in one batch and summed. The optimizer turns both loops into
    // vector code, so this measures the machinery of the queue and little else.
    group.bench_function("send_and_read_10k_counters", |b| {
        let mut world = World::new();
        let mut schedule = Schedule::new();
        schedule.add_stage("update").unwrap();
        schedule
            .add_system("update", move |mut out: EventWriter<Ping>| {
                out.send_batch((0..count as u32).map(Ping));
            })
            .unwrap();
        schedule
            .add_system(
                "update",
                |mut reader: EventReader<Ping>, mut sum: ResMut<Sum>| {
                    sum.0 += reader.read().map(|ping| u64::from(ping.0)).sum::<u64>();
                },
            )
            .unwrap();
        world.insert_resource(Sum(0));
        b.iter(|| run_schedule(&mut world, &mut schedule, None));
    });
    // A usual use: one event per entity found by a query, read by another system that looks at each.
    group.bench_function("one_event_per_entity_10k", |b| {
        let mut world = bodies(count);
        let mut schedule = Schedule::new();
        schedule.add_stage("update").unwrap();
        schedule
            .add_system(
                "update",
                |q: Query<(Entity, &Position)>, mut out: EventWriter<Impact>| {
                    for (entity, position) in &q {
                        out.send(Impact {
                            entity,
                            strength: position.0,
                        });
                    }
                },
            )
            .unwrap();
        schedule
            .add_system(
                "update",
                |mut reader: EventReader<Impact>, mut sum: ResMut<Sum>| {
                    for impact in reader.read() {
                        sum.0 = sum.0.wrapping_add(black_box(impact.entity).index() as u64);
                        black_box(impact.strength);
                    }
                },
            )
            .unwrap();
        world.insert_resource(Sum(0));
        b.iter(|| run_schedule(&mut world, &mut schedule, None));
    });
    group.finish();
}

#[derive(Clone, Debug)]
struct Impact {
    entity: Entity,
    strength: f32,
}

#[derive(Default)]
struct Sum(u64);

fn scene_files(c: &mut Criterion) {
    let mut group = c.benchmark_group("scene");
    let registry = fixture_registry();
    let count = 10_000_usize;
    let mut original = World::new();
    register_fixtures(&mut original);
    for index in 0..count {
        let entity = original
            .spawn_desc(ObjectDesc::new(format!("object {index}")))
            .unwrap();
        original
            .insert(
                entity,
                Health {
                    current: 1,
                    max: 10,
                },
            )
            .unwrap();
        original.insert(entity, Label("label".into())).unwrap();
        original.insert(entity, Marker).unwrap();
        original
            .insert(
                entity,
                Transform::from_translation(Vec3::new(index as f32, 0.0, 0.0)),
            )
            .unwrap();
    }
    let data = original.save_scene(&registry).unwrap();
    group.throughput(Throughput::Elements(count as u64));
    group.bench_function("save_scene", |b| {
        b.iter(|| original.save_scene(&registry).unwrap())
    });
    group.bench_function("capture_generic", |b| {
        b.iter(|| capture(&original, &registry).unwrap());
    });
    group.bench_function("load_scene", |b| {
        b.iter_batched(
            || {
                let mut world = World::new();
                register_fixtures(&mut world);
                world
            },
            |mut world| {
                world.load_scene(&data, &registry).unwrap();
                world
            },
            BatchSize::LargeInput,
        );
    });
    group.bench_function("apply_generic", |b| {
        b.iter_batched(
            || {
                let mut world = World::new();
                register_fixtures(&mut world);
                world
            },
            |mut world| {
                apply(&mut world, &data, &registry).unwrap();
                world
            },
            BatchSize::LargeInput,
        );
    });
    let text = original.save_scene_json(&registry).unwrap();
    group.bench_function("json_text_load", |b| {
        b.iter_batched(
            || {
                let mut world = World::new();
                register_fixtures(&mut world);
                world
            },
            |mut world| {
                world.load_scene_json(&text, &registry).unwrap();
                world
            },
            BatchSize::LargeInput,
        );
    });
    group.finish();
}

/// `roots` trees of `1 + children` objects, each with a transform.
fn forest(roots: usize, children: usize) -> (World, Vec<Entity>) {
    let mut world = World::new();
    let mut all = Vec::with_capacity(roots * (1 + children));
    for root_index in 0..roots {
        let root = world.spawn();
        world
            .insert(
                root,
                Transform::from_translation(Vec3::new(root_index as f32, 0.0, 0.0)),
            )
            .unwrap();
        all.push(root);
        for child_index in 0..children {
            let child = world
                .spawn_desc(ObjectDesc::default().with_parent(root.into()))
                .unwrap();
            world
                .insert(
                    child,
                    Transform::from_translation(Vec3::new(0.0, child_index as f32, 0.0)),
                )
                .unwrap();
            all.push(child);
        }
    }
    (world, all)
}

fn transforms(c: &mut Criterion) {
    let mut group = c.benchmark_group("transform_propagation");
    let (roots, children) = (1_000, 99);
    let total = roots * (1 + children);
    group.throughput(Throughput::Elements(total as u64));
    let (mut world, all) = forest(roots, children);
    world.propagate_transforms().unwrap();
    group.bench_function("full_walk_nothing_changed", |b| {
        b.iter(|| world.propagate_transforms_full().unwrap());
    });
    group.bench_function("incremental_nothing_changed", |b| {
        b.iter(|| world.propagate_transforms().unwrap());
    });
    group.bench_function("incremental_1_percent_of_subtrees_moved", |b| {
        b.iter(|| {
            for root in all.iter().step_by(children + 1).take(roots / 100) {
                world.get_mut::<Transform>(*root).unwrap().translation.z += 1.0;
            }
            world.propagate_transforms().unwrap();
        });
    });
    group.bench_function("incremental_every_object_moved", |b| {
        b.iter(|| {
            for entity in &all {
                world.get_mut::<Transform>(*entity).unwrap().translation.z += 1.0;
            }
            world.propagate_transforms().unwrap();
        });
    });
    group.bench_function("full_walk_every_object_moved", |b| {
        b.iter(|| {
            for entity in &all {
                world.get_mut::<Transform>(*entity).unwrap().translation.z += 1.0;
            }
            world.propagate_transforms_full().unwrap();
        });
    });
    // The cost of moving the objects alone, to subtract from the two lines above.
    group.bench_function("only_moving_every_object", |b| {
        b.iter(|| {
            for entity in &all {
                world.get_mut::<Transform>(*entity).unwrap().translation.z += 1.0;
            }
        });
    });
    group.finish();
}

criterion_group!(
    benches,
    building,
    archetype_moves,
    queries,
    change_filters,
    schedules,
    commands,
    events,
    scene_files,
    transforms
);
criterion_main!(benches);
