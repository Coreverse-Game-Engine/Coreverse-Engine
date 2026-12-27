//! Behaviours that change the scene at random while it updates, some of them failing: after every update the
//! scene's bookkeeping must still agree with itself.

use std::panic::{AssertUnwindSafe, catch_unwind};

use object_system::{FrameContext, ObjectDesc, ObjectId, Scene, SceneError, SceneExt};
use oop::{Behaviour, OopScene, UpdateContext};
use reflection::Reflect;

/// Does one random thing each update; `state` is the seed of a small deterministic generator.
#[derive(Default, Reflect)]
#[reflect(name = "oop_chaos::Chaos")]
struct Chaos {
    state: u64,
}

impl Chaos {
    fn below(&mut self, bound: usize) -> usize {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        (self.state % bound as u64) as usize
    }
}

fn pick(chaos: &mut Chaos, scene: &OopScene) -> ObjectId {
    let objects = scene.objects();
    objects[chaos.below(objects.len())]
}

impl Behaviour for Chaos {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        let me = cx.object();
        let frame = *cx.frame();
        let scene = cx.scene();
        let choice = self.below(12);
        let other = pick(self, scene);
        match choice {
            0 | 1 if scene.object_count() < 40 => {
                let parent = if scene.contains(me) { me } else { other };
                let child = scene
                    .create_object(ObjectDesc::new("child").with_parent(parent))
                    .unwrap();
                let state = self.below(usize::MAX) as u64 | 1;
                scene.add(child, Chaos { state }).unwrap();
            }
            2 if scene.object_count() > 4 => scene.destroy_object(other).unwrap(),
            3 => {
                let enabled = self.below(3) != 0;
                scene.set_enabled(other, enabled).unwrap();
            }
            4 => {
                let moved = pick(self, scene);
                // A move that would make a loop is refused, which is fine.
                let _ = scene.set_parent(moved, Some(other));
            }
            5 => {
                // `Err` when the target is the running component's object and it was removed before.
                let _ = scene.remove::<Chaos>(other);
            }
            6 => {
                let state = self.below(usize::MAX) as u64 | 1;
                let _ = scene.add(other, Chaos { state });
            }
            7 => assert!(matches!(
                scene.update(&frame),
                Err(SceneError::Unsupported { .. })
            )),
            8 if self.below(4) == 0 => panic!("chaos"),
            _ => {}
        }
        scene.check_integrity().unwrap();
    }
}

#[test]
fn random_behaviours_never_break_the_scene() {
    let (seeds, updates) = if cfg!(miri) { (2, 10) } else { (60, 60) };
    for seed in 1..=seeds {
        let mut scene = OopScene::new();
        scene.register_behaviour::<Chaos>().unwrap();
        let mut frame = FrameContext::default();
        for update in 0..updates {
            // Keep a few actors alive: behaviours destroy and disable each other.
            while scene.object_count() < 4 || update % 10 == 0 && scene.object_count() < 8 {
                let object = scene.create_object(ObjectDesc::new("actor")).unwrap();
                let state = (seed * 1_000 + scene.object_count() as u64 + update) | 1;
                scene.add(object, Chaos { state }).unwrap();
            }
            frame = frame.next(0.016);
            // A panic ends that update; the scene must be as consistent as after any other.
            let _ = catch_unwind(AssertUnwindSafe(|| scene.update(&frame).unwrap()));
            scene
                .check_integrity()
                .unwrap_or_else(|error| panic!("seed {seed}, update {update}: {error}"));
        }
    }
}
