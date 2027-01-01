//! Criterion benchmarks for the `oop` crate: an update, enabling and disabling, destroying and transform
//! propagation, on wide and on deep hierarchies.
//!
//! Run with `cargo bench -p oop`; add `--quick` for a fast, rough pass. Read the numbers as ratios between
//! benchmarks of one run, not as absolute figures.
#![allow(missing_docs)]

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use object_system::{
    ComponentRegistrar, FrameContext, ObjectDesc, ObjectId, Scene, SceneExt, Transform,
};
use oop::{Behaviour, OopScene, UpdateContext};
use reflection::Reflect;

#[derive(Default, Reflect)]
#[reflect(name = "oop_bench::Tick")]
struct Tick {
    count: u64,
}

impl Behaviour for Tick {
    fn update(&mut self, _: &mut UpdateContext<'_>) {
        self.count = self.count.wrapping_add(1);
    }
}

const SIZES: [usize; 2] = [1_000, 10_000];
const SHAPES: [&str; 2] = ["wide", "deep"];

fn build(count: usize, shape: &str) -> (OopScene, Vec<ObjectId>) {
    let mut scene = OopScene::new();
    scene.register_behaviour::<Tick>().unwrap();
    scene.register_component::<Transform>().unwrap();
    let mut ids: Vec<ObjectId> = Vec::with_capacity(count);
    for _ in 0..count {
        let mut desc = ObjectDesc::new("o");
        let parent = if shape == "deep" {
            ids.last()
        } else {
            ids.first()
        };
        desc.parent = parent.copied();
        let id = scene.create_object(desc).unwrap();
        scene.add(id, Tick::default()).unwrap();
        scene.add(id, Transform::IDENTITY).unwrap();
        ids.push(id);
    }
    (scene, ids)
}

fn benches(c: &mut Criterion) {
    for shape in SHAPES {
        for size in SIZES {
            let id = BenchmarkId::new(shape, size);
            let frame = FrameContext::default().next(1.0 / 60.0);

            let (mut scene, ids) = build(size, shape);
            scene.update(&frame).unwrap();
            c.benchmark_group("update")
                .bench_function(id.clone(), |b| b.iter(|| scene.update(&frame).unwrap()));
            c.benchmark_group("disable_enable")
                .bench_function(id.clone(), |b| {
                    b.iter(|| {
                        scene.set_enabled(ids[0], false).unwrap();
                        scene.set_enabled(ids[0], true).unwrap();
                    });
                });
            c.benchmark_group("propagate")
                .bench_function(id.clone(), |b| {
                    b.iter(|| {
                        scene.get_mut::<Transform>(ids[0]).unwrap().translation.x += 1.0;
                        scene.propagate_transforms();
                    });
                });
            c.benchmark_group("destroy_many").bench_function(id, |b| {
                b.iter_batched_ref(
                    || build(size, shape),
                    |(scene, ids)| scene.destroy_many(ids).unwrap(),
                    BatchSize::LargeInput,
                );
            });
        }
    }
}

criterion_group!(oop_benches, benches);
criterion_main!(oop_benches);
