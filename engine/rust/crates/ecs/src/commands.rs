//! Deferred commands: changes to the world recorded now and applied later, in order.
//!
//! While a query is running, the world is borrowed, so the entities it visits cannot be spawned, despawned or
//! given other components on the spot. A [`Commands`] queue records such changes instead; when the borrow is over,
//! [`World::apply_commands`] (or [`Commands::apply`]) carries them out one by one in the order they were
//! recorded.
//!
//! ```ignore
//! let mut commands = Commands::new();
//! for (entity, health) in world.query::<(Entity, &Health)>() {
//!     if health.current <= 0 {
//!         commands.entity(entity).despawn();
//!     }
//! }
//! let report = world.apply_commands(&mut commands);
//! ```
//!
//! # Entities that do not exist yet
//!
//! `commands.spawn()` cannot return an [`Entity`]: the world is not there to make it. It returns an
//! [`EntityCommands`] for the entity to be, whose [`id`](EntityCommands::id) is an [`EntityTarget`] that later
//! commands of the same queue can use (`commands.entity(target).insert(..)`, `set_parent(target)`). After the
//! queue is applied, [`CommandReport::entity`] turns a [`PendingEntity`] into the real [`Entity`]. A pending
//! handle is good for one queue and one `apply`; used anywhere else it names nothing.
//!
//! # When a command fails
//!
//! Commands are not all-or-nothing as a batch. A command that fails (the entity was despawned by an earlier
//! command, a persistent id is taken, a component of that type is already there) is recorded in the
//! [`CommandReport`] and the rest still run, as each change the world accepts is complete by itself. Look at
//! [`CommandReport::errors`] after applying.

use std::sync::atomic::{AtomicU64, Ordering};

use object_system::{Component, ObjectDesc, SceneError};

use crate::entity::Entity;
use crate::resource::Resource;
use crate::world::World;

/// Gives every queue, and every `apply` of it, an id, so that a handle can be recognised as belonging to it.
static NEXT_QUEUE: AtomicU64 = AtomicU64::new(1);

fn next_queue_id() -> u64 {
    NEXT_QUEUE.fetch_add(1, Ordering::Relaxed)
}

/// An entity that a queue is going to spawn: good for one queue and one `apply`. See
/// [`CommandReport::entity`].
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct PendingEntity {
    queue: u64,
    index: usize,
}

/// The entity a command acts on: one that exists, or one that an earlier command of the same queue spawns.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum EntityTarget {
    /// An entity of the world.
    Existing(Entity),
    /// An entity the queue is going to spawn.
    Pending(PendingEntity),
}

impl From<Entity> for EntityTarget {
    fn from(entity: Entity) -> Self {
        Self::Existing(entity)
    }
}

impl From<PendingEntity> for EntityTarget {
    fn from(pending: PendingEntity) -> Self {
        Self::Pending(pending)
    }
}

/// Why one command could not be carried out.
#[derive(Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum CommandFailure {
    /// The world refused the change.
    #[error(transparent)]
    Scene(#[from] SceneError),
    /// The command acts on an entity that was to be spawned, but it was not: its spawn failed, or the handle is
    /// from another queue or an earlier `apply`.
    #[error("the entity this command acts on was not spawned")]
    TargetNotSpawned,
}

/// A command that failed, and where it was in the queue.
#[derive(Debug, PartialEq, thiserror::Error)]
#[error("command {index} failed: {failure}")]
pub struct CommandError {
    /// The position of the command in the queue, from 0.
    pub index: usize,
    /// Why it failed.
    pub failure: CommandFailure,
}

/// What happened when a queue was applied.
#[derive(Debug, Default, PartialEq)]
#[must_use = "a command that failed is recorded in the report, nowhere else"]
pub struct CommandReport {
    queue: u64,
    commands: usize,
    spawned: Vec<Option<Entity>>,
    errors: Vec<CommandError>,
}

impl CommandReport {
    /// The number of commands that were in the queue.
    #[must_use]
    pub fn command_count(&self) -> usize {
        self.commands
    }

    /// The commands that failed, in queue order.
    #[must_use]
    pub fn errors(&self) -> &[CommandError] {
        &self.errors
    }

    /// Whether every command succeeded.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }

    /// The entity that was spawned for `pending`; `None` if the handle is from another queue or apply, or the
    /// spawn failed.
    #[must_use]
    pub fn entity(&self, pending: PendingEntity) -> Option<Entity> {
        if pending.queue != self.queue {
            return None;
        }
        self.spawned.get(pending.index).copied().flatten()
    }

    /// Every entity this apply spawned, in the order of the `spawn` commands (a failed spawn gives `None`).
    #[must_use]
    pub fn spawned(&self) -> &[Option<Entity>] {
        &self.spawned
    }
}

/// What a command needs while it runs: the entities spawned so far.
struct Resolver {
    queue: u64,
    spawned: Vec<Option<Entity>>,
}

impl Resolver {
    fn resolve(&self, target: EntityTarget) -> Result<Entity, CommandFailure> {
        match target {
            EntityTarget::Existing(entity) => Ok(entity),
            EntityTarget::Pending(pending) if pending.queue == self.queue => self
                .spawned
                .get(pending.index)
                .copied()
                .flatten()
                .ok_or(CommandFailure::TargetNotSpawned),
            EntityTarget::Pending(_) => Err(CommandFailure::TargetNotSpawned),
        }
    }
}

type Op = Box<dyn FnOnce(&mut World, &mut Resolver) -> Result<(), CommandFailure> + Send>;

/// A queue of deferred changes to a [`World`]: recorded now, applied later, in order, by [`apply`](Self::apply)
/// or [`World::apply_commands`]. A command that fails is reported and the rest still run; a handle to an entity
/// that is not spawned yet ([`PendingEntity`]) is good for one queue and one apply.
///
/// It is plain data (`Send`), made without a world, so a system can fill its own while others run, and the queues
/// are applied one after the other where it is safe to change the world.
pub struct Commands {
    queue: u64,
    ops: Vec<Op>,
    spawns: usize,
}

impl Commands {
    /// An empty queue.
    #[must_use]
    pub fn new() -> Self {
        Self {
            queue: next_queue_id(),
            ops: Vec::new(),
            spawns: 0,
        }
    }

    /// The number of recorded commands.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ops.len()
    }

    /// Whether nothing is recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    /// Records the spawn of an entity with no components: an enabled root with an empty name and a new persistent
    /// id.
    pub fn spawn(&mut self) -> EntityCommands<'_> {
        self.spawn_desc(ObjectDesc::default())
    }

    /// Records the spawn of an entity from an object description. `desc.parent`, if any, must be an entity of
    /// the world; to put it under an entity that is not spawned yet, use
    /// [`EntityCommands::set_parent`].
    pub fn spawn_desc(&mut self, desc: ObjectDesc) -> EntityCommands<'_> {
        let pending = PendingEntity {
            queue: self.queue,
            index: self.spawns,
        };
        self.spawns += 1;
        self.push(move |world, resolver| match world.spawn_desc(desc) {
            Ok(entity) => {
                resolver.spawned[pending.index] = Some(entity);
                Ok(())
            }
            Err(error) => Err(error.into()),
        });
        EntityCommands {
            commands: self,
            target: EntityTarget::Pending(pending),
        }
    }

    /// Starts recording commands for an entity: one that exists, or one that this queue spawns.
    pub fn entity(&mut self, target: impl Into<EntityTarget>) -> EntityCommands<'_> {
        EntityCommands {
            commands: self,
            target: target.into(),
        }
    }

    /// Records despawning all of `entities` and what is below them with one
    /// [`World::despawn_many`](crate::World::despawn_many), which is linear where one `despawn` command per entity
    /// is quadratic in the number of siblings. If one of them is not alive when the command runs, the command fails
    /// and nothing is despawned.
    pub fn despawn_many(&mut self, entities: impl IntoIterator<Item = Entity>) {
        let entities: Vec<Entity> = entities.into_iter().collect();
        self.push(move |world, _| {
            world.despawn_many(&entities)?;
            Ok(())
        });
    }

    /// Records putting `value` in the world as the resource of its type (a resource of the type that is there
    /// is replaced).
    pub fn insert_resource<T: Resource>(&mut self, value: T) {
        self.push(move |world, _| {
            world.insert_resource(value);
            Ok(())
        });
    }

    /// Records taking the resource `T` out of the world; nothing happens if there is none.
    pub fn remove_resource<T: Resource>(&mut self) {
        self.push(|world, _| {
            world.remove_resource::<T>();
            Ok(())
        });
    }

    /// Records sending an event to the world's queue of `E`, to be read by the systems of the next stage (or the
    /// next frame).
    pub fn send_event<E: Send + Sync + 'static>(&mut self, event: E) {
        self.push(move |world, _| {
            world.send_event(event);
            Ok(())
        });
    }

    /// Records any change to the world as a closure; it runs in its turn, like the other commands.
    pub fn custom(
        &mut self,
        change: impl FnOnce(&mut World) -> Result<(), SceneError> + Send + 'static,
    ) {
        self.push(move |world, _| change(world).map_err(CommandFailure::from));
    }

    fn push(
        &mut self,
        op: impl FnOnce(&mut World, &mut Resolver) -> Result<(), CommandFailure> + Send + 'static,
    ) {
        self.ops.push(Box::new(op));
    }

    /// Carries out every recorded command on `world`, in order, and empties the queue. The queue can be used
    /// again; handles from before this call no longer name anything.
    pub fn apply(&mut self, world: &mut World) -> CommandReport {
        let queue = self.queue;
        let mut resolver = Resolver {
            queue,
            spawned: vec![None; self.spawns],
        };
        let ops = std::mem::take(&mut self.ops);
        let commands = ops.len();
        let mut errors = Vec::new();
        for (index, op) in ops.into_iter().enumerate() {
            if let Err(failure) = op(world, &mut resolver) {
                errors.push(CommandError { index, failure });
            }
        }
        self.queue = next_queue_id();
        self.spawns = 0;
        CommandReport {
            queue,
            commands,
            spawned: resolver.spawned,
            errors,
        }
    }
}

impl Default for Commands {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for Commands {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Commands")
            .field("commands", &self.ops.len())
            .field("spawns", &self.spawns)
            .finish()
    }
}

/// Records commands for one entity. Made by [`Commands::spawn`], [`Commands::spawn_desc`] and
/// [`Commands::entity`]; every method records one command and returns `self` for chaining.
pub struct EntityCommands<'a> {
    commands: &'a mut Commands,
    target: EntityTarget,
}

impl EntityCommands<'_> {
    /// The entity these commands act on, for use in later commands of the same queue.
    #[must_use]
    pub fn id(&self) -> EntityTarget {
        self.target
    }

    /// The handle of the entity, if this queue spawns it, to find the real [`Entity`] in the
    /// [`CommandReport`] afterwards.
    #[must_use]
    pub fn pending(&self) -> Option<PendingEntity> {
        match self.target {
            EntityTarget::Pending(pending) => Some(pending),
            EntityTarget::Existing(_) => None,
        }
    }

    fn record(
        &mut self,
        change: impl FnOnce(&mut World, Entity) -> Result<(), SceneError> + Send + 'static,
    ) -> &mut Self {
        let target = self.target;
        self.commands.push(move |world, resolver| {
            let entity = resolver.resolve(target)?;
            change(world, entity).map_err(CommandFailure::from)
        });
        self
    }

    /// Records adding a component (registering its type if the world has not seen it, like
    /// [`World::insert`]).
    pub fn insert<T: Component>(&mut self, value: T) -> &mut Self {
        self.record(move |world, entity| world.insert(entity, value))
    }

    /// Records removing the `T` component.
    pub fn remove<T: Component>(&mut self) -> &mut Self {
        self.record(|world, entity| world.remove::<T>(entity))
    }

    /// Records despawning the entity and its descendants.
    pub fn despawn(&mut self) -> &mut Self {
        self.record(|world, entity| world.despawn(entity))
    }

    /// Records making `parent` the parent of the entity.
    pub fn set_parent(&mut self, parent: impl Into<EntityTarget>) -> &mut Self {
        let parent = parent.into();
        let target = self.target;
        self.commands.push(move |world, resolver| {
            let entity = resolver.resolve(target)?;
            let parent = resolver.resolve(parent)?;
            world
                .reparent(entity, Some(parent))
                .map_err(CommandFailure::from)
        });
        self
    }

    /// Records making `parent` the parent of the entity while keeping its place in the world (see
    /// [`World::set_parent_keeping_world_transform`]).
    pub fn set_parent_keeping_world_transform(
        &mut self,
        parent: impl Into<EntityTarget>,
    ) -> &mut Self {
        let parent = parent.into();
        let target = self.target;
        self.commands.push(move |world, resolver| {
            let entity = resolver.resolve(target)?;
            let parent = resolver.resolve(parent)?;
            world
                .set_parent_keeping_world_transform(entity, Some(parent))
                .map_err(CommandFailure::from)
        });
        self
    }

    /// Records making the entity a root.
    pub fn clear_parent(&mut self) -> &mut Self {
        self.record(|world, entity| world.reparent(entity, None))
    }

    /// Records renaming the entity.
    pub fn set_name(&mut self, name: impl Into<String>) -> &mut Self {
        let name = name.into();
        self.record(move |world, entity| world.rename(entity, &name))
    }

    /// Records switching the entity on or off.
    pub fn set_enabled(&mut self, enabled: bool) -> &mut Self {
        self.record(move |world, entity| world.set_enabled_flag(entity, enabled))
    }
}

impl World {
    /// Carries out the commands of `commands` on this world, in order, and empties the queue. Same as
    /// [`Commands::apply`].
    pub fn apply_commands(&mut self, commands: &mut Commands) -> CommandReport {
        commands.apply(self)
    }
}
