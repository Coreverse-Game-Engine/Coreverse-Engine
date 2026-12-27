//! Behaviours: the classic object model's way to run code.

use object_system::{Component, FrameContext, ObjectId};

use crate::scene::OopScene;

/// A component that runs code once per update.
///
/// A behaviour is an ordinary reflected component (so it is saved, shown by the inspector and moved to the other
/// model like any other) that also has an [`update`](Self::update) method. Register it with
/// [`OopScene::register_behaviour`]. This is the whole of the OOP model's "virtual method": there is no class
/// hierarchy, and a behaviour is what the ECS would call one system over one component, which is what makes
/// converting between the models mechanical.
pub trait Behaviour: Component {
    /// Called once per [`Scene::update`](object_system::Scene::update), for every behaviour of every active
    /// object, in hierarchy order (an object before its children, siblings in the order they were attached,
    /// the behaviours of one object in the order they were added).
    fn update(&mut self, cx: &mut UpdateContext<'_>);
}

/// What a behaviour is given while it updates: which object it is on, the frame, and the whole scene.
///
/// Through [`scene`](Self::scene) a behaviour can do anything the scene allows: read and change other objects
/// and their components, create and destroy objects (also its own), add and remove components. Two rules keep
/// that safe:
///
/// * A behaviour reaches **its own component** only through `&mut self`: while it runs, the scene refuses to
///   hand that component out ([`SceneError::ComponentBusy`](object_system::SceneError::ComponentBusy)).
<<<<<<< HEAD
/// * What an update runs is fixed when it starts. A behaviour that appears during it (a new object or
///   component, an object that gets enabled) is first updated in the next one; one that goes away (destroyed,
///   removed, disabled) is skipped from then on.
=======
/// * The order of an update is fixed when it starts. An object created during an update is first updated in
///   the next one; an object destroyed during an update is skipped from then on.
>>>>>>> 77c39d358ef6b6613accf1345397858a831df1bf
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

    /// The frame being updated.
    #[must_use]
    pub fn frame(&self) -> &FrameContext {
        self.frame
    }

    /// The scene.
    pub fn scene(&mut self) -> &mut OopScene {
        self.scene
    }
}
