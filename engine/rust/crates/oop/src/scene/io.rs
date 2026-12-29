//! Saving a scene to the model-neutral [`SceneData`] and loading it, under the names the ECS uses.

use object_system::ObjectId;
use object_system::data::{self, SceneData, SceneDataError};
use reflection::TypeRegistry;

use super::OopScene;

impl OopScene {
    /// The scene as data, with the components of an object in the order they were added.
    ///
    /// # Errors
    ///
    /// As [`data::capture`]; inside a behaviour its own component cannot be read.
    pub fn save_scene(&self, registry: &TypeRegistry) -> Result<SceneData, SceneDataError> {
        data::capture(self, registry)
    }

    /// Adds the objects of `data` to the scene, whichever model it was saved from, and computes the world
    /// transforms. Returns the new objects in the order of the data. Their behaviours start with the next
    /// update. Nothing is added if it fails.
    ///
    /// # Errors
    ///
    /// As [`data::apply`].
    pub fn load_scene(
        &mut self,
        data: &SceneData,
        registry: &TypeRegistry,
    ) -> Result<Vec<ObjectId>, SceneDataError> {
        let created = data::apply(self, data, registry)?;
        self.propagate_transforms();
        Ok(created)
    }
}
