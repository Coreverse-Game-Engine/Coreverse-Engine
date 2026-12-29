//! A scene moved to the real ECS and back: nothing is lost, and both models place the objects alike.

use std::collections::BTreeMap;

use ecs::{Entity, World};
use math::{Degrees, Quat, Vec3};
use object_system::data::SceneData;
use object_system::{
    ComponentRegistrar, FrameContext, GlobalTransform, ObjectDesc, ObjectId, ObjectModel,
    ObjectRef, ObjectUuid, Scene, SceneExt, Transform,
};
use oop::{Behaviour, OopScene, UpdateContext};
use reflection::{Reflect, TypeRegistry};

/// Turns towards nothing in particular; what matters is its saved state.
#[derive(Default, Reflect)]
#[reflect(name = "oop_cross::Follow")]
struct Follow {
    target: ObjectRef,
    updates: u32,
}

impl Behaviour for Follow {
    fn update(&mut self, _: &mut UpdateContext<'_>) {
        self.updates += 1;
    }
}

#[derive(Default, Reflect)]
#[reflect(name = "oop_cross::Health")]
struct Health {
    points: i32,
}

fn registry() -> TypeRegistry {
    let mut registry = TypeRegistry::new();
    registry.register::<Transform>().unwrap();
    registry.register::<Follow>().unwrap();
    registry.register::<Health>().unwrap();
    registry
}

fn classic() -> OopScene {
    let mut scene = OopScene::new();
    scene.register_component::<Transform>().unwrap();
    scene.register_component::<Health>().unwrap();
    scene.register_behaviour::<Follow>().unwrap();
    scene
}

fn world() -> World {
    let mut world = World::new();
    world.register_component::<Transform>().unwrap();
    world.register_component::<Health>().unwrap();
    world.register_component::<Follow>().unwrap();
    world
}

/// A random number below `bound` from a small deterministic generator.
fn below(state: &mut u64, bound: u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state % bound
}

fn random_transform(state: &mut u64) -> Transform {
    let mut number = || below(state, 9) as f32 - 4.0;
    let translation = Vec3::new(number(), number(), number());
    let rotation = Quat::from_axis_angle(Vec3::Y, Degrees(number() * 30.0));
    let scale = Vec3::splat(1.0 + number().abs() / 4.0);
    Transform::new(translation, rotation, scale)
}

/// A tree with transforms (some objects without), components, references and disabled objects.
fn random_scene(seed: u64) -> OopScene {
    let mut state = seed * 2 + 1;
    let mut scene = classic();
    let mut objects: Vec<ObjectId> = Vec::new();
    for index in 0..30 {
        let mut desc = ObjectDesc::new(format!("object {index}"));
        if !objects.is_empty() && below(&mut state, 3) != 0 {
            desc.parent = Some(objects[below(&mut state, objects.len() as u64) as usize]);
        }
        if below(&mut state, 5) == 0 {
            desc = desc.disabled();
        }
        let id = scene.create_object(desc).unwrap();
        if below(&mut state, 4) != 0 {
            scene.add(id, random_transform(&mut state)).unwrap();
        }
        if below(&mut state, 2) == 0 {
            let points = below(&mut state, 100) as i32;
            scene.add(id, Health { points }).unwrap();
        }
        if below(&mut state, 3) == 0 && !objects.is_empty() {
            let other = objects[below(&mut state, objects.len() as u64) as usize];
            let target = ObjectRef::to(&scene, other).unwrap();
            scene.add(id, Follow { target, updates: 3 }).unwrap();
        }
        objects.push(id);
    }
    scene
}

/// The data without what a model may choose: its tag and the order of the components.
fn comparable(mut data: SceneData) -> SceneData {
    data.model = ObjectModel::Oop;
    for object in &mut data.objects {
        object
            .components
            .sort_by(|a, b| a.type_path.cmp(&b.type_path));
    }
    data
}

fn classic_matrices(scene: &OopScene) -> BTreeMap<ObjectUuid, Option<GlobalTransform>> {
    scene
        .objects()
        .into_iter()
        .map(|id| (scene.uuid(id).unwrap(), scene.global_transform(id)))
        .collect()
}

fn world_matrices(world: &World) -> BTreeMap<ObjectUuid, Option<GlobalTransform>> {
    world
        .objects()
        .into_iter()
        .map(|id| {
            let global = world.get::<GlobalTransform>(Entity::from(id)).ok().copied();
            (world.uuid(id).unwrap(), global)
        })
        .collect()
}

#[test]
fn a_scene_moves_to_the_ecs_and_back_without_loss() {
    let registry = registry();
    for seed in 1..=if cfg!(miri) { 2 } else { 40 } {
        let mut original = random_scene(seed);
        original.propagate_transforms();
        let data = original.save_scene(&registry).unwrap();
        let text = data.to_json_string().unwrap();

        let mut ecs_world = world();
        let parsed = SceneData::from_json_str(&text).unwrap();
        ecs_world.load_scene(&parsed, &registry).unwrap();
        ecs_world.propagate_transforms().unwrap();
        assert_eq!(
            world_matrices(&ecs_world),
            classic_matrices(&original),
            "seed {seed}: the models place the objects differently"
        );

        let there = ecs_world.save_scene(&registry).unwrap();
        assert_eq!(there.model, ObjectModel::Ecs);
        assert_eq!(
            comparable(there.clone()),
            comparable(data.clone()),
            "seed {seed}"
        );

        let mut back = classic();
        back.load_scene(&there, &registry).unwrap();
        assert_eq!(
            comparable(back.save_scene(&registry).unwrap()),
            comparable(data),
            "seed {seed}"
        );
        assert_eq!(
            classic_matrices(&back),
            classic_matrices(&original),
            "seed {seed}"
        );
        back.check_integrity().unwrap();
    }
}

#[test]
fn behaviours_go_on_from_the_state_that_came_back() {
    let registry = registry();
    let mut original = classic();
    let target = original.create_object(ObjectDesc::new("target")).unwrap();
    let follower = original.create_object(ObjectDesc::new("follower")).unwrap();
    let target_ref = ObjectRef::to(&original, target).unwrap();
    original
        .add(
            follower,
            Follow {
                target: target_ref,
                updates: 0,
            },
        )
        .unwrap();
    original.update(&FrameContext::default().next(0.1)).unwrap();

    let mut ecs_world = world();
    ecs_world
        .load_scene(&original.save_scene(&registry).unwrap(), &registry)
        .unwrap();
    let mut back = classic();
    back.load_scene(&ecs_world.save_scene(&registry).unwrap(), &registry)
        .unwrap();
    back.update(&FrameContext::default().next(0.1)).unwrap();

    let follower = back.find_by_name("follower").unwrap();
    let follow = back.get::<Follow>(follower).unwrap();
    assert_eq!(follow.updates, 2);
    assert_eq!(follow.target.resolve(&back), back.find_by_name("target"));
}
