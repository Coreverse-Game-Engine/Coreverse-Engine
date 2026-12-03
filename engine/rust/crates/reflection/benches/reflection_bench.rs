//! Criterion benchmarks for the `reflection` crate.
//!
//! Run them with `cargo bench -p reflection` (add `-- <filter>` to run one group, for example
//! `-- access` or `-- registry`). The groups:
//!
//! * `path/*`: parsing a path (`items[2].count`), and reading it three ways: the text each time
//!   (`get_path`: parse + walk), a path parsed once (`reflect`) and a typed read of a parsed path.
//! * `apply/*`: `Reflect::apply` of a value of the same type onto a struct, onto a list of 64 structs and onto a map.
//! * `clone_value/*`: `Reflect::clone_value` (a structural clone into dynamic values) next to the plain `Clone`
//!   of the same value, and `reflect_eq` next to `PartialEq`.
//! * `registry/*`: finding a registration by `TypeId`, by path, by alias and by hash, in a registry of a few
//!   hundred types, and `create_default` by name.
//! * `access/*`: what the derive costs next to a plain field access: `plain` (the field itself), `field_by_name`
//!   (`Struct::field("health")`), `field_at` (`Struct::field_at(0)`), `path_parsed` and `path_text`; read and write.
//!
//! Every input goes through `black_box`. The numbers depend on the machine; compare the variants of one group
//! with each other, not with numbers from another machine.
#![allow(missing_docs)]

use std::collections::{BTreeMap, HashMap};
use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use reflection::{GetPath, Reflect, ReflectPath, ReflectRef, Struct, TypeRegistry};

#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(name = "bench::Stats", alias = "bench::OldStats")]
struct Stats {
    health: u32,
    mana: u32,
    speed: f32,
}

#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(name = "bench::Item")]
struct Item {
    id: u32,
    count: u32,
}

#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(name = "bench::Player")]
struct Player {
    name: String,
    stats: Stats,
    items: Vec<Item>,
    scores: BTreeMap<String, u32>,
}

fn player(items: u32) -> Player {
    Player {
        name: "Hero".to_string(),
        stats: Stats {
            health: 100,
            mana: 50,
            speed: 1.5,
        },
        items: (0..items).map(|id| Item { id, count: id * 2 }).collect(),
        scores: (0..8).map(|n| (format!("level{n}"), n * 10)).collect(),
    }
}

/// Types that only exist to fill the registry: `Filler0` .. `Filler63` (each a struct with two fields and a
/// `ReflectDefault`; their paths are the default ones, `<crate>::FillerN`).
macro_rules! fillers {
    ($($name:ident),* $(,)?) => {
        $(
            #[derive(Reflect, Default)]
            #[reflect(Default)]
            struct $name {
                a: u32,
                b: String,
            }
        )*

        fn register_fillers(registry: &mut TypeRegistry) {
            $( registry.register::<$name>().unwrap(); )*
        }
    };
}

fillers!(
    Filler0, Filler1, Filler2, Filler3, Filler4, Filler5, Filler6, Filler7, Filler8, Filler9,
    Filler10, Filler11, Filler12, Filler13, Filler14, Filler15, Filler16, Filler17, Filler18,
    Filler19, Filler20, Filler21, Filler22, Filler23, Filler24, Filler25, Filler26, Filler27,
    Filler28, Filler29, Filler30, Filler31, Filler32, Filler33, Filler34, Filler35, Filler36,
    Filler37, Filler38, Filler39, Filler40, Filler41, Filler42, Filler43, Filler44, Filler45,
    Filler46, Filler47, Filler48, Filler49, Filler50, Filler51, Filler52, Filler53, Filler54,
    Filler55, Filler56, Filler57, Filler58, Filler59, Filler60, Filler61, Filler62, Filler63,
);

fn path_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("path");
    let mut value = player(16);

    group.bench_function("parse_short", |b| {
        b.iter(|| ReflectPath::parse(black_box("stats.health")).unwrap());
    });
    group.bench_function("parse_long", |b| {
        b.iter(|| ReflectPath::parse(black_box("items[12].count")).unwrap());
    });
    group.bench_function("get_text", |b| {
        b.iter(|| {
            black_box(&value)
                .reflect_path(black_box("items[12].count"))
                .unwrap()
                .type_info()
                .path()
        });
    });
    let parsed = ReflectPath::parse("items[12].count").unwrap();
    group.bench_function("get_parsed", |b| {
        b.iter(|| {
            parsed
                .reflect(black_box(&value) as &dyn Reflect)
                .unwrap()
                .type_info()
                .path()
        });
    });
    group.bench_function("get_typed_text", |b| {
        b.iter(|| {
            *black_box(&value)
                .get_path::<u32>(black_box("items[12].count"))
                .unwrap()
        });
    });
    group.bench_function("set_typed_text", |b| {
        b.iter(|| {
            *value
                .get_path_mut::<u32>(black_box("items[12].count"))
                .unwrap() = black_box(7);
        });
    });
    group.finish();
}

fn apply_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("apply");

    let mut stats = Stats::default();
    let source = Stats {
        health: 1,
        mana: 2,
        speed: 3.0,
    };
    group.bench_function("struct_3_fields", |b| {
        b.iter(|| stats.apply(black_box(&source) as &dyn Reflect).unwrap());
    });

    let mut list = vec![Item::default(); 64];
    let list_source: Vec<Item> = (0..64).map(|id| Item { id, count: id }).collect();
    group.bench_function("list_of_64_structs", |b| {
        b.iter(|| list.apply(black_box(&list_source) as &dyn Reflect).unwrap());
    });

    let mut map: HashMap<String, u32> = HashMap::new();
    let map_source: HashMap<String, u32> = (0..16).map(|n| (format!("key{n}"), n)).collect();
    group.bench_function("map_of_16", |b| {
        b.iter(|| map.apply(black_box(&map_source) as &dyn Reflect).unwrap());
    });

    let mut target = player(16);
    let player_source = player(16);
    group.bench_function("nested_player", |b| {
        b.iter(|| {
            target
                .apply(black_box(&player_source) as &dyn Reflect)
                .unwrap()
        });
    });
    group.finish();
}

fn clone_and_equality_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("clone_value");
    let small = Stats::default();
    let large = player(64);
    let large_copy = large.clone();

    group.bench_function("struct_3_fields", |b| {
        b.iter(|| black_box(&small as &dyn Reflect).clone_value().unwrap());
    });
    group.bench_function("struct_3_fields_plain_clone", |b| {
        b.iter(|| black_box(&small).clone());
    });
    group.bench_function("player_64_items", |b| {
        b.iter(|| black_box(&large as &dyn Reflect).clone_value().unwrap());
    });
    group.bench_function("player_64_items_plain_clone", |b| {
        b.iter(|| black_box(&large).clone());
    });
    group.bench_function("reflect_eq_player_64_items", |b| {
        b.iter(|| {
            black_box(&large as &dyn Reflect).reflect_eq(black_box(&large_copy as &dyn Reflect))
        });
    });
    group.bench_function("partial_eq_player_64_items", |b| {
        b.iter(|| black_box(&large) == black_box(&large_copy));
    });
    group.finish();
}

fn registry_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("registry");
    let mut registry = TypeRegistry::new();
    registry.register::<Player>().unwrap();
    register_fillers(&mut registry);
    let id = registry.get_by_type::<Player>().unwrap().info().id();
    let filler_path = registry.get_by_type::<Filler40>().unwrap().path();

    group.bench_function("get_by_type", |b| {
        b.iter(|| registry.get_by_type::<Player>().is_some());
    });
    group.bench_function("get_by_path", |b| {
        b.iter(|| registry.get_by_path(black_box("bench::Player")).is_some());
    });
    group.bench_function("get_by_alias", |b| {
        b.iter(|| registry.get_by_path(black_box("bench::OldStats")).is_some());
    });
    group.bench_function("get_by_id", |b| {
        b.iter(|| registry.get_by_id(black_box(id)).is_some());
    });
    group.bench_function("get_by_path_miss", |b| {
        b.iter(|| registry.get_by_path(black_box("bench::Nope")).is_some());
    });
    group.bench_function("create_default", |b| {
        b.iter(|| {
            registry.create_default(black_box(filler_path)).unwrap()
        });
    });
    group.bench_function("register_65_roots", |b| {
        b.iter(|| {
            let mut fresh = TypeRegistry::new();
            fresh.register::<Player>().unwrap();
            register_fillers(&mut fresh);
            fresh.len()
        });
    });
    group.bench_function("validate", |b| b.iter(|| registry.validate().len()));
    group.bench_function("to_json", |b| b.iter(|| registry.to_json().len()));
    group.finish();
}

/// The cost of the derive next to a plain field access. `plain` is what the compiler makes of `stats.health`;
/// the others go through `dyn Reflect`.
fn access_benches(c: &mut Criterion) {
    let mut group = c.benchmark_group("access");
    let mut stats = Stats {
        health: 100,
        mana: 50,
        speed: 1.5,
    };

    group.bench_function("read_plain", |b| b.iter(|| black_box(&stats).health));
    group.bench_function("read_field_by_name", |b| {
        b.iter(|| {
            let view: &dyn Struct = match (black_box(&stats) as &dyn Reflect).reflect_ref() {
                ReflectRef::Struct(view) => view,
                _ => unreachable!(),
            };
            *view
                .field(black_box("health"))
                .unwrap()
                .downcast_ref::<u32>()
                .unwrap()
        });
    });
    group.bench_function("read_field_at", |b| {
        b.iter(|| {
            let view: &dyn Struct = match (black_box(&stats) as &dyn Reflect).reflect_ref() {
                ReflectRef::Struct(view) => view,
                _ => unreachable!(),
            };
            *view
                .field_at(black_box(0))
                .unwrap()
                .downcast_ref::<u32>()
                .unwrap()
        });
    });
    let parsed = ReflectPath::parse("health").unwrap();
    group.bench_function("read_path_parsed", |b| {
        b.iter(|| {
            *parsed
                .reflect(black_box(&stats) as &dyn Reflect)
                .unwrap()
                .downcast_ref::<u32>()
                .unwrap()
        });
    });
    group.bench_function("read_path_text", |b| {
        b.iter(|| {
            *black_box(&stats)
                .get_path::<u32>(black_box("health"))
                .unwrap()
        });
    });

    group.bench_function("write_plain", |b| {
        b.iter(|| stats.health = black_box(7));
    });
    group.bench_function("write_field_by_name", |b| {
        b.iter(|| {
            let view: &mut dyn Struct = match (&mut stats as &mut dyn Reflect).reflect_mut() {
                reflection::ReflectMut::Struct(view) => view,
                _ => unreachable!(),
            };
            *view
                .field_mut(black_box("health"))
                .unwrap()
                .downcast_mut::<u32>()
                .unwrap() = black_box(7);
        });
    });
    group.bench_function("write_path_text", |b| {
        b.iter(|| {
            *stats.get_path_mut::<u32>(black_box("health")).unwrap() = black_box(7);
        });
    });
    group.finish();
}

criterion_group!(
    benches,
    path_benches,
    apply_benches,
    clone_and_equality_benches,
    registry_benches,
    access_benches
);
criterion_main!(benches);
