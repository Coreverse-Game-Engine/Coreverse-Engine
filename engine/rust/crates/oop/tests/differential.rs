//! The classic scene and the reference scene, given the same random operations, must agree on everything they
//! can be asked.

use std::mem::discriminant;

use math::Vec3;
use object_system::conformance::{
    Health, Label, Marker, Scratch, Unregistered, fixture_registry, register_fixtures,
};
use object_system::data::capture;
use object_system::reference::ReferenceScene;
use object_system::{ObjectDesc, ObjectId, ObjectUuid, Scene, SceneError, SceneResult, Transform};
use oop::OopScene;
use reflection::{Reflect, TypeKey, Typed};

/// A small deterministic generator (xorshift64*), so a failing seed can be replayed.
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

fn key<T: Typed>() -> TypeKey {
    T::static_type_info().key()
}

fn random_component(rng: &mut Rng) -> Box<dyn Reflect> {
    let n = rng.next();
    match rng.below(6) {
        0 => Box::new(Health {
            current: n as i32,
            max: (n >> 32) as i32,
        }),
        1 => Box::new(Label(format!("label{}", n % 1000))),
        2 => Box::new(Marker),
        3 => Box::new(Scratch { value: n as u32 }),
        4 => Box::new(Transform::from_translation(Vec3::new(
            (n % 100) as f32,
            0.5,
            -1.0,
        ))),
        _ => Box::new(Unregistered { value: 1 }),
    }
}

fn random_key(rng: &mut Rng) -> TypeKey {
    match rng.below(6) {
        0 => key::<Health>(),
        1 => key::<Label>(),
        2 => key::<Marker>(),
        3 => key::<Scratch>(),
        4 => key::<Transform>(),
        _ => key::<Unregistered>(),
    }
}

/// The same result in both scenes: equal success, or the same kind of error (the ids inside may differ).
fn same_outcome<T: std::fmt::Debug>(a: &SceneResult<T>, b: &SceneResult<T>, what: &str) {
    match (a, b) {
        (Ok(_), Ok(_)) => {}
        (Err(x), Err(y)) => assert_eq!(
            discriminant(x),
            discriminant(y),
            "{what}: {x:?} against {y:?}"
        ),
        _ => panic!("{what}: {a:?} against {b:?}"),
    }
}

fn find(scene: &dyn Scene, uuid: ObjectUuid) -> ObjectId {
    scene
        .find_by_uuid(uuid)
        .expect("both scenes hold the object")
}

fn run(seed: u64, steps: usize) {
    let registry = fixture_registry();
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut classic = OopScene::new();
    let mut reference = ReferenceScene::new();
    register_fixtures(&mut classic);
    register_fixtures(&mut reference);
    let mut alive: Vec<ObjectUuid> = Vec::new();

    for step in 0..steps {
        let what = format!("seed {seed}, step {step}");
        let choice = rng.below(100);
        if alive.is_empty() || choice < 22 {
            let uuid = ObjectUuid::new();
            let parent =
                (!alive.is_empty() && rng.below(3) != 0).then(|| alive[rng.below(alive.len())]);
            let disabled = rng.below(5) == 0;
            let mut results = Vec::new();
            for scene in [&mut classic as &mut dyn Scene, &mut reference] {
                let mut desc = ObjectDesc::new(format!("object {step}")).with_uuid(uuid);
                if let Some(parent) = parent {
                    desc = desc.with_parent(find(scene, parent));
                }
                if disabled {
                    desc = desc.disabled();
                }
                results.push(scene.create_object(desc));
            }
            same_outcome(&results[0], &results[1], &what);
            alive.push(uuid);
            continue;
        }
        let target = alive[rng.below(alive.len())];
        let other = alive[rng.below(alive.len())];
        let seed_for_op = rng.next();
        let outcome: Vec<SceneResult<()>> = [&mut classic as &mut dyn Scene, &mut reference]
            .into_iter()
            .map(|scene| {
                let mut op_rng = Rng(seed_for_op | 1);
                let id = find(scene, target);
                match choice {
                    22..=31 => scene.destroy_object(id),
                    32..=43 => {
                        let parent = (op_rng.below(4) != 0).then(|| find(scene, other));
                        scene.set_parent(id, parent)
                    }
                    44..=49 => scene.set_name(id, &format!("renamed {}", op_rng.below(5))),
                    50..=55 => scene.set_enabled(id, op_rng.below(2) == 0),
                    56..=80 => scene.add_component(id, random_component(&mut op_rng)),
                    _ => scene.remove_component(id, random_key(&mut op_rng)),
                }
            })
            .collect();
        same_outcome(&outcome[0], &outcome[1], &what);
        if matches!(choice, 22..=31) && outcome[0].is_ok() {
            // The object and everything below it is gone from both.
            alive.retain(|&uuid| classic.find_by_uuid(uuid).is_some());
            let still: Vec<_> = alive
                .iter()
                .filter(|&&u| reference.find_by_uuid(u).is_some())
                .collect();
            assert_eq!(
                still.len(),
                alive.len(),
                "{what}: the scenes destroyed different objects"
            );
        }

        classic
            .check_integrity()
            .unwrap_or_else(|error| panic!("{what}: {error}"));
        assert_eq!(classic.object_count(), reference.object_count(), "{what}");
        // The model tag differs on purpose; the objects must not.
        // Only the classic scene keeps the order of components.
        let mut ours = capture(&classic, &registry).unwrap();
        for object in &mut ours.objects {
            object
                .components
                .sort_by(|a, b| a.type_path.cmp(&b.type_path));
        }
        assert_eq!(
            ours.objects,
            capture(&reference, &registry).unwrap().objects,
            "{what}: the scenes differ"
        );
        // Transient components are not captured; compare the full set of component types, and the values of
        // the one the capture leaves out.
        for &uuid in &alive {
            let (a, b) = (find(&classic, uuid), find(&reference, uuid));
            let mut types_a = classic.component_types(a).unwrap();
            let mut types_b = reference.component_types(b).unwrap();
            types_a.sort_by_key(|k| k.path());
            types_b.sort_by_key(|k| k.path());
            assert_eq!(types_a, types_b, "{what}");
            if let (Ok(x), Ok(y)) = (
                classic.component(a, key::<Scratch>()),
                reference.component(b, key::<Scratch>()),
            ) {
                assert_eq!(
                    x.downcast_ref::<Scratch>().unwrap(),
                    y.downcast_ref::<Scratch>().unwrap(),
                    "{what}"
                );
            }
        }
    }
}

#[test]
fn random_operations_agree_with_the_reference_scene() {
    // Miri is slow; a few short runs still cover every operation.
    let (seeds, steps) = if cfg!(miri) { (3, 60) } else { (40, 250) };
    for seed in 1..=seeds {
        run(seed, steps);
    }
}

#[test]
fn a_long_run_agrees_too() {
    run(0xC0FFEE, if cfg!(miri) { 100 } else { 3_000 });
}

#[test]
fn errors_are_the_same_kind() {
    // A spot check of the comparison itself: it must notice a difference.
    let a: SceneResult<()> = Err(SceneError::NilUuid);
    let b: SceneResult<()> = Ok(());
    let result = std::panic::catch_unwind(|| same_outcome(&a, &b, "x"));
    assert!(result.is_err());
}
