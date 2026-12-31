//! A small game written with the public API only: a hero walks along a line and picks up coins, a spawner drops
//! new ones, a referee keeps the score and ends the game.

use math::Vec3;
use object_system::{
    ComponentRegistrar, FrameContext, ObjectDesc, ObjectRef, Scene, SceneExt, Transform,
};
use oop::{Behaviour, OopScene, UpdateContext};
use reflection::Reflect;

/// Resource: which way the player pushes, -1 to 1.
struct Input(f32);

/// Resource: how the game is going.
#[derive(Default)]
struct Score {
    points: u32,
    coins_gone: u32,
}

struct CoinTaken {
    value: u32,
}

#[derive(Default, Reflect)]
#[reflect(name = "oop_game::Hero")]
struct Hero {
    speed: f32,
}

impl Behaviour for Hero {
    fn fixed_update(&mut self, cx: &mut UpdateContext<'_>) {
        let push = cx.resource::<Input>().map_or(0.0, |input| input.0);
        let step = push * self.speed * cx.frame().delta_seconds;
        if let Ok(transform) = cx.get_mut::<Transform>() {
            transform.translation.x += step;
        }
    }
}

#[derive(Default, Reflect)]
#[reflect(name = "oop_game::Coin")]
struct Coin {
    value: u32,
    hero: ObjectRef,
}

impl Behaviour for Coin {
    // After the hero has moved.
    const PRIORITY: i32 = -1;

    fn fixed_update(&mut self, cx: &mut UpdateContext<'_>) {
        let me = cx.object();
        let Some(hero) = self.hero.resolve(cx.scene()) else {
            return;
        };
        let at = |scene: &OopScene, id| scene.get::<Transform>(id).map(|t| t.translation.x);
        let (Ok(mine), Ok(theirs)) = (at(cx.scene(), me), at(cx.scene(), hero)) else {
            return;
        };
        if (mine - theirs).abs() < 0.25 && self.value > 0 {
            cx.send_event(CoinTaken { value: self.value });
            // Further fixed steps of this update must not take it again.
            self.value = 0;
            cx.commands().destroy(me);
        }
    }

    fn on_destroy(&mut self, cx: &mut UpdateContext<'_>) {
        if let Some(score) = cx.resource_mut::<Score>() {
            score.coins_gone += 1;
        }
    }
}

/// Puts a coin one unit further along every half second, up to `left` of them.
#[derive(Default, Reflect)]
#[reflect(name = "oop_game::Spawner")]
struct Spawner {
    left: u32,
    next_at: f32,
    waited: f32,
}

impl Behaviour for Spawner {
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        self.waited += cx.frame().delta_seconds;
        if self.left == 0 || self.waited < 0.5 {
            return;
        }
        self.waited -= 0.5;
        self.left -= 1;
        self.next_at += 1.0;
        let Some(hero) = cx.scene().find::<Hero>() else {
            return;
        };
        let hero = ObjectRef::to(cx.scene(), hero).unwrap_or(ObjectRef::NONE);
        let at = Transform::from_translation(Vec3::new(self.next_at, 0.0, 0.0));
        let mut commands = cx.commands();
        let coin = commands.spawn(ObjectDesc::new("coin"));
        commands.add(coin, at);
        commands.add(coin, Coin { value: 10, hero });
    }
}

#[derive(Default, Reflect)]
#[reflect(name = "oop_game::Referee")]
struct Referee {
    goal: u32,
}

impl Behaviour for Referee {
    fn late_update(&mut self, cx: &mut UpdateContext<'_>) {
        let won: u32 = cx
            .events::<CoinTaken>()
            .iter()
            .map(|taken| taken.value)
            .sum();
        let Some(score) = cx.resource_mut::<Score>() else {
            return;
        };
        score.points += won;
        if score.points >= self.goal
            && let Some(hero) = cx.scene().find::<Hero>()
        {
            cx.commands().set_enabled(hero, false);
        }
    }
}

#[test]
fn the_hero_collects_the_coins_and_wins() {
    let mut scene = OopScene::new();
    scene.register_component::<Transform>().unwrap();
    scene.register_behaviour::<Hero>().unwrap();
    scene.register_behaviour::<Coin>().unwrap();
    scene.register_behaviour::<Spawner>().unwrap();
    scene.register_behaviour::<Referee>().unwrap();
    scene.insert_resource(Input(1.0));
    scene.insert_resource(Score::default());

    let rules = scene.create_object(ObjectDesc::new("rules")).unwrap();
    scene
        .add(
            rules,
            Spawner {
                left: 3,
                ..Spawner::default()
            },
        )
        .unwrap();
    scene.add(rules, Referee { goal: 30 }).unwrap();
    let hero = scene.create_object(ObjectDesc::new("hero")).unwrap();
    scene.add(hero, Transform::IDENTITY).unwrap();
    scene.add(hero, Hero { speed: 1.0 }).unwrap();

    let mut frame = FrameContext::default();
    for _ in 0..600 {
        frame = frame.next(1.0 / 60.0);
        scene.update(&frame).unwrap();
        assert!(scene.take_command_errors().is_empty());
        if !scene.is_enabled(hero).unwrap() {
            break;
        }
    }

    let score = scene.resource::<Score>().unwrap();
    assert_eq!((score.points, score.coins_gone), (30, 3));
    assert!(!scene.is_enabled(hero).unwrap(), "the game is over");
    assert!(scene.find::<Coin>().is_none());
    assert!(frame.elapsed_seconds < 3.5);
    scene.check_integrity().unwrap();
}
