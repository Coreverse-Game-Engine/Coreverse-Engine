//! Behaviours: the classic object model's way to run code.

use object_system::{Component, FrameContext, ObjectId, SceneExt, SceneResult};

use crate::commands::Commands;
use crate::scene::OopScene;

/// A component that runs code: once per update, and at the turning points of its life.
///
/// A behaviour is an ordinary reflected component (so it is saved, shown by the inspector and moved to the other
/// model like any other) that also has methods the scene calls, such as [`update`](Self::update); all of them have an empty default. Register it with
/// [`OopScene::register_behaviour`]. This is the whole of the OOP model's "virtual method": there is no class
/// hierarchy, and a behaviour is what the ECS would call one system over one component, which is what makes
/// converting between the models mechanical.
///
/// # Life
///
/// Nothing is called on a behaviour until its scene is updated, so a scene that is only edited runs no code.
///
/// 1. [`on_enable`](Self::on_enable) at the start of an update in which its object is active, the first time and
///    every time after it was disabled.
/// 2. [`on_start`](Self::on_start) once, after `on_enable` and before the first `update`.
/// 3. [`update`](Self::update) on every update while active.
/// 4. [`on_disable`](Self::on_disable) when its object stops being active, or before it goes away. It pairs with
///    `on_enable`.
/// 5. [`on_destroy`](Self::on_destroy) before the component or its object goes away, if it was ever enabled.
///
/// Dropping the scene calls nothing. Whether a behaviour has started is not saved: after loading, its life begins
/// again.
pub trait Behaviour: Component {
    /// Behaviours of a higher priority run before behaviours of a lower one, in every phase of an update; those
    /// of equal priority run in hierarchy order. It does not change the order of `on_disable` and `on_destroy`.
    const PRIORITY: i32 = 0;

    /// Called when the behaviour becomes active: at the start of an update, before `on_start` and `update`.
    fn on_enable(&mut self, cx: &mut UpdateContext<'_>) {
        let _ = cx;
    }

    /// Called once in the behaviour's life, before its first `update`. Every behaviour that became active in the
    /// same update has had its `on_enable` by then.
    fn on_start(&mut self, cx: &mut UpdateContext<'_>) {
        let _ = cx;
    }

    /// Called zero or more times per update, once for every fixed step of time that has passed (see
    /// [`OopScene::set_fixed_timestep`]), before `update`. `cx.frame().delta_seconds` is the length of a step.
    fn fixed_update(&mut self, cx: &mut UpdateContext<'_>) {
        let _ = cx;
    }

    /// Called once per [`Scene::update`](object_system::Scene::update), for every behaviour of every active
    /// object, in order of [`PRIORITY`](Self::PRIORITY), then in hierarchy order (an object before its children,
    /// siblings in the order they were attached, the behaviours of one object in the order they were added).
    fn update(&mut self, cx: &mut UpdateContext<'_>) {
        let _ = cx;
    }

    /// Called once per update, after every `update` of it has run: for what follows other objects, such as a
    /// camera.
    fn late_update(&mut self, cx: &mut UpdateContext<'_>) {
        let _ = cx;
    }

    /// Called when the behaviour stops being active: its object or an ancestor was disabled, or it is about to
    /// be removed or destroyed.
    fn on_disable(&mut self, cx: &mut UpdateContext<'_>) {
        let _ = cx;
    }

    /// Called last, while the object is still alive.
    fn on_destroy(&mut self, cx: &mut UpdateContext<'_>) {
        let _ = cx;
    }
}

/// Which method of a behaviour to call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hook {
    Enable,
    Start,
    FixedUpdate,
    Update,
    LateUpdate,
    Disable,
    Destroy,
}

/// What a behaviour is given in each of its methods: which object it is on, the frame, and the whole scene.
///
/// Through [`scene`](Self::scene) a behaviour can do anything the scene allows: read and change other objects
/// and their components, create and destroy objects (also its own), add and remove components. Through
/// [`commands`](Self::commands) it can record such changes to be made later. Three rules keep that safe:
///
/// * A behaviour reaches **its own component** only through `&mut self`: while it runs, the scene refuses to
///   hand that component out ([`SceneError::ComponentBusy`](object_system::SceneError::ComponentBusy)).
/// * Destroying the object of a behaviour that is running takes effect when that method has returned.
/// * What an update runs is fixed when it starts. A behaviour that appears during it (a new object or
///   component, an object that gets enabled) is first run in the next one; one that goes away (destroyed,
///   removed, disabled) is skipped from then on.
pub struct UpdateContext<'a> {
    pub(crate) object: ObjectId,
    pub(crate) frame: &'a FrameContext,
    pub(crate) scene: &'a mut OopScene,
}

impl UpdateContext<'_> {
    /// The object this behaviour is a component of.
    #[must_use]
    pub fn object(&self) -> ObjectId {
        self.object
    }

    /// The frame being updated; outside an update (the host destroys or disables something), the last one.
    /// During the fixed steps, `delta_seconds` is the length of a step and `elapsed_seconds` the time of all
    /// steps so far.
    #[must_use]
    pub fn frame(&self) -> &FrameContext {
        self.frame
    }

    /// The scene.
    pub fn scene(&mut self) -> &mut OopScene {
        self.scene
    }

    /// Records changes that are made after the update, not now.
    pub fn commands(&mut self) -> Commands<'_> {
        self.scene.commands()
    }

    /// Another component of this object; short for `cx.scene().get(cx.object())`.
    ///
    /// # Errors
    ///
    /// As [`SceneExt::get`]; the running behaviour's own component is
    /// [`ComponentBusy`](object_system::SceneError::ComponentBusy).
    pub fn get<T: Component>(&self) -> SceneResult<&T> {
        self.scene.get(self.object)
    }

    /// Another component of this object, to change.
    ///
    /// # Errors
    ///
    /// As [`get`](Self::get).
    pub fn get_mut<T: Component>(&mut self) -> SceneResult<&mut T> {
        self.scene.get_mut(self.object)
    }

    /// A resource of the scene; see [`OopScene::insert_resource`].
    #[must_use]
    pub fn resource<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.scene.resource()
    }

    /// A resource of the scene, to change.
    pub fn resource_mut<T: Send + Sync + 'static>(&mut self) -> Option<&mut T> {
        self.scene.resource_mut()
    }

    /// Sends an event that behaviours can read during the next update.
    pub fn send_event<E: Send + Sync + 'static>(&mut self, event: E) {
        self.scene.send_event(event);
    }

    /// The events of this type that can be read in this update; see [`OopScene::events`]. Read them in `update`
    /// or `late_update`: `fixed_update` runs any number of times per update and would see them that often.
    #[must_use]
    pub fn events<E: Send + Sync + 'static>(&self) -> &[E] {
        self.scene.events()
    }
}
