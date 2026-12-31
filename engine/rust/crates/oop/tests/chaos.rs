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
    enabled: bool,
    woken: bool,
    started: bool,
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

impl Chaos {
    /// One random change to the scene. Any of them may be refused (the target is going away) or be about a
    /// component that is not there.
    fn act(&mut self, cx: &mut UpdateContext<'_>) {
        let me = cx.object();
        let frame = *cx.frame();
        let choice = self.below(14);
        let other = pick(self, cx.scene());
        let state = self.below(usize::MAX) as u64 | 1;
        let fresh = Chaos {
            state,
            ..Chaos::default()
        };
        let scene = cx.scene();
        match choice {
            0 | 1 if scene.object_count() < 40 => {
                let parent = if scene.contains(me) { me } else { other };
                if let Ok(child) = scene.create_object(ObjectDesc::new("child").with_parent(parent))
                {
                    let _ = scene.add(child, fresh);
                }
            }
            2 if scene.object_count() > 4 => scene.destroy_object(other).unwrap(),
            3 => {
                let enabled = self.below(3) != 0;
                scene.set_enabled(other, enabled).unwrap();
            }
            4 => {
                let moved = pick(self, scene);
                let _ = scene.set_parent(moved, Some(other));
            }
            5 => {
                let _ = scene.remove::<Chaos>(other);
            }
            6 => {
                let _ = scene.add(other, fresh);
            }
            7 => assert!(matches!(
                scene.update(&frame),
                Err(SceneError::Unsupported { .. })
            )),
            8 if self.below(4) == 0 => panic!("chaos"),
            9 => cx.commands().destroy(other),
            10 => cx.commands().add(other, fresh),
            11 if scene.object_count() < 40 => {
                let mut commands = cx.commands();
                let uuid = commands.spawn(ObjectDesc::new("spawned"));
                commands.add(uuid, fresh);
            }
            _ => {}
        }
        cx.scene().check_integrity().unwrap();
    }
}

impl Behaviour for Chaos {
    fn on_enable(&mut self, cx: &mut UpdateContext<'_>) {
        assert!(!self.enabled, "enabled twice");
        (self.enabled, self.woken) = (true, true);
        self.act(cx);
    }

    fn on_start(&mut self, cx: &mut UpdateContext<'_>) {
        assert!(self.enabled && !self.started, "started wrongly");
        self.started = true;
        self.act(cx);
    }

    fn fixed_update(&mut self, cx: &mut UpdateContext<'_>) {
        assert!(
            self.enabled && self.started,
            "fixed update before its start"
        );
        // Seldom: there can be many steps in one update.
        if self.below(4) == 0 {
            self.act(cx);
        }
    }

    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        assert!(self.enabled && self.started, "updated before its start");
        self.act(cx);
    }

    fn late_update(&mut self, cx: &mut UpdateContext<'_>) {
        assert!(self.enabled && self.started, "late update before its start");
        if self.below(3) == 0 {
            self.act(cx);
        }
    }

    fn on_disable(&mut self, cx: &mut UpdateContext<'_>) {
        assert!(self.enabled, "disabled without being enabled");
        self.enabled = false;
        let me = cx.object();
        assert!(cx.scene().contains(me));
        self.act(cx);
    }

    fn on_destroy(&mut self, cx: &mut UpdateContext<'_>) {
        assert!(self.woken && !self.enabled, "destroyed wrongly");
        self.woken = false;
        let me = cx.object();
        assert!(cx.scene().contains(me));
        self.act(cx);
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
                scene
                    .add(
                        object,
                        Chaos {
                            state,
                            ..Chaos::default()
                        },
                    )
                    .unwrap();
            }
            frame = frame.next([0.0, 0.016, 0.05, 0.3][(seed + update) as usize % 4]);
            // A panic ends that update; the scene must be as consistent as after any other.
            let _ = catch_unwind(AssertUnwindSafe(|| scene.update(&frame).unwrap()));
            // The host changes things too, which also calls behaviours.
            if let Some(&target) = scene.objects().first()
                && update % 3 == 0
            {
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    if update % 2 == 0 {
                        scene.destroy_object(target).unwrap();
                    } else {
                        scene.set_enabled(target, false).unwrap();
                    }
                }));
            }
            scene
                .check_integrity()
                .unwrap_or_else(|error| panic!("seed {seed}, update {update}: {error}"));
        }
    }
}
