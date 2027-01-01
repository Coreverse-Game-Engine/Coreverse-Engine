//! The scene checking its own bookkeeping.

use std::collections::HashSet;

use object_system::ObjectId;

use super::OopScene;

impl OopScene {
    /// Checks that the scene's bookkeeping agrees with itself: parents and children agree, every object is
    /// reachable from the roots, the persistent ids are complete, the free slots are free, and every component
    /// is of a registered type and holds its value (except while its behaviour runs). It is meant for tests and
    /// diagnostics, and takes time proportional to the scene.
    ///
    /// # Errors
    ///
    /// A description of the first inconsistency found.
    pub fn check_integrity(&self) -> Result<(), String> {
        let occupied = self
            .slots
            .iter()
            .filter(|slot| slot.object.is_some())
            .count();
        if occupied != self.live || self.by_uuid.len() != self.live {
            return Err(format!(
                "{} live objects, {occupied} occupied slots, {} uuids",
                self.live,
                self.by_uuid.len()
            ));
        }
        let mut free = HashSet::new();
        for &index in &self.free {
            let empty = self
                .slots
                .get(index as usize)
                .is_some_and(|slot| slot.object.is_none());
            if !empty || !free.insert(index) {
                return Err(format!("slot {index} is wrongly listed as free"));
            }
        }

        // Walk down from the roots: every object must be met exactly once, under its parent.
        let mut seen = HashSet::new();
        let mut serials = HashSet::new();
        let mut stack: Vec<(ObjectId, Option<ObjectId>)> =
            self.roots.iter().map(|&root| (root, None)).collect();
        while let Some((id, parent)) = stack.pop() {
            let object = self
                .object(id)
                .map_err(|_| format!("the hierarchy names {id}, which is not alive"))?;
            if !seen.insert(id) {
                return Err(format!("{id} is in the hierarchy twice"));
            }
            if object.parent != parent {
                return Err(format!("{id} and its parent disagree"));
            }
            if self.by_uuid.get(&object.uuid) != Some(&id) {
                return Err(format!("the uuid of {id} does not lead back to it"));
            }
            let mut keys = HashSet::new();
            for slot in &object.components {
                let path = slot.key.path();
                if !keys.insert(slot.key) {
                    return Err(format!("{id} has `{path}` twice"));
                }
                if slot.serial >= self.serial || !serials.insert(slot.serial) {
                    return Err(format!("{id}: the serial of `{path}` is not unique"));
                }
                if self.registry.get(slot.key).is_none() {
                    return Err(format!("{id}: `{path}` is not registered"));
                }
                match &slot.value {
                    Some(value) if value.type_info().key() != slot.key => {
                        return Err(format!("{id}: `{path}` holds another type"));
                    }
                    None if self.run.depth == 0 => {
                        return Err(format!("{id}: the value of `{path}` is missing"));
                    }
                    _ => {}
                }
            }
            // Parents are checked before their children, so the parent's `active` can be relied on.
            let parent_active =
                parent.is_none_or(|parent| self.object(parent).is_ok_and(|parent| parent.active));
            let active = parent_active && object.enabled;
            if object.active != active {
                return Err(format!("{id}: whether it is active is out of date"));
            }
            for slot in &object.components {
                let life = slot.life;
                let broken = (life.enabled || life.started) && !life.woken && self.run.depth == 0
                    || life.enabled && !active && self.run.depth == 0
                    || slot.removing && self.run.depth == 0;
                if broken {
                    return Err(format!(
                        "{id}: the life of `{}` is in a wrong state",
                        slot.key.path()
                    ));
                }
            }
            stack.extend(object.children.iter().map(|&child| (child, Some(id))));
        }
        if self.run.depth == 0 && !(self.run.dying.is_empty() && self.run.pending.is_empty()) {
            return Err("a destroy or remove was left undone".to_owned());
        }
        if self.run.depth == 0
            && !self.run.updating
            && !self.run.applying
            && !self.run.commands.is_empty()
        {
            return Err("commands were left unapplied".to_owned());
        }
        if seen.len() != self.live {
            return Err(format!(
                "{} of {} objects are reachable from the roots",
                seen.len(),
                self.live
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use object_system::{ComponentRegistrar, ObjectDesc, Scene, SceneExt, Transform};

    use super::*;

    fn scene() -> (OopScene, ObjectId, ObjectId) {
        let mut scene = OopScene::new();
        scene.register_component::<Transform>().unwrap();
        let parent = scene.create_object(ObjectDesc::new("parent")).unwrap();
        let child = scene
            .create_object(ObjectDesc::new("child").with_parent(parent))
            .unwrap();
        scene.add(child, Transform::IDENTITY).unwrap();
        scene.check_integrity().unwrap();
        (scene, parent, child)
    }

    #[test]
    fn a_child_missing_from_its_parent_is_found() {
        let (mut scene, parent, _) = scene();
        scene.object_mut(parent).unwrap().children.clear();
        assert!(scene.check_integrity().unwrap_err().contains("reachable"));
    }

    #[test]
    fn a_lost_component_value_is_found() {
        let (mut scene, _, child) = scene();
        scene.object_mut(child).unwrap().components[0].value = None;
        assert!(scene.check_integrity().unwrap_err().contains("missing"));
    }

    #[test]
    fn a_wrong_count_and_a_used_free_slot_are_found() {
        let (mut scene, parent, _) = scene();
        scene.free.push(parent.index());
        assert!(scene.check_integrity().unwrap_err().contains("free"));
        scene.free.clear();
        scene.live += 1;
        assert!(scene.check_integrity().is_err());
    }
}
