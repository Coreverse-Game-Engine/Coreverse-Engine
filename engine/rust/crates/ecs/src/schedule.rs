//! The schedule: stages of systems, run in order, with systems that cannot interfere running at the same time.
//!
//! # What a schedule promises
//!
//! * **Stages** run one after the other, in the order they were added. At the end of a stage the
//!   [`Commands`] queues of its systems are applied, one queue after the other, in the order the systems were
//!   added to the stage: a stage boundary is where spawned entities appear and despawned ones go.
//! * **Inside a stage** the result is the one you would get by running the systems one after the other in the
//!   order they were added (commands aside). Two systems whose queries [conflict](crate::Access::is_compatible) keep that
//!   order; two that do not may run at the same time on a [`ThreadPool`], since they touch different data or only
//!   read it. Running with a pool, without one, or on a pool of one thread gives the same world.
//!
//! # How it runs in parallel without `unsafe`
//!
//! The systems of a stage are sorted into **waves**: a system goes into the wave after the last earlier system it
//! conflicts with, so all systems of one wave are pairwise compatible. For each wave the scheduler takes the
//! world's columns apart (every column is a separate object): a column that one system changes goes to that
//! system alone, a column that several systems only read goes to all of them as a shared reference. Each system
//! then runs as a job of [`ThreadPool::scope`] holding its own columns; when the wave is done the next one is
//! prepared. A wave with one system runs on the calling thread.

use threading::ThreadPool;

use object_system::FrameContext;

use crate::archetype::Archetype;
use crate::commands::{CommandError, Commands};
use crate::component::ComponentId;
use crate::entity::Entity;
use crate::hierarchy::HierarchyView;
use crate::query::{ArchetypeView, ColumnNeed, ColumnRef, ColumnSet, Prepare};
use crate::resource::{ResourceAccess, ResourceFeed, split_resources};
use crate::system::{IntoSystem, System, SystemError};
use crate::world::World;

/// Why a system could not be added to a schedule.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ScheduleError {
    /// There is no stage with this name.
    #[error("no stage called `{0}`")]
    UnknownStage(String),
    /// A stage with this name exists already.
    #[error("a stage called `{0}` exists already")]
    DuplicateStage(String),
    /// The function cannot be a system.
    #[error(transparent)]
    System(#[from] SystemError),
}

/// A command that failed when the queue of a system was applied.
#[derive(Debug, PartialEq)]
pub struct SystemCommandError {
    /// The name of the system whose queue it was.
    pub system: String,
    /// What failed.
    pub error: CommandError,
}

/// A system that was not run because a resource it cannot do without is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedSystem {
    /// The name of the stage.
    pub stage: String,
    /// The name of the system.
    pub system: String,
    /// The names of the missing resource types.
    pub missing: Vec<&'static str>,
}

/// What happened in one stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageReport {
    /// The name of the stage.
    pub name: String,
    /// The number of systems it ran.
    pub systems: usize,
    /// The number of waves they were sorted into (systems of one wave may run at the same time).
    pub waves: usize,
}

/// What happened in one run of a schedule.
#[derive(Debug, Default, PartialEq)]
#[must_use = "a command that failed is recorded in the report, nowhere else"]
pub struct ScheduleReport {
    stages: Vec<StageReport>,
    command_errors: Vec<SystemCommandError>,
    skipped: Vec<SkippedSystem>,
}

impl ScheduleReport {
    /// One entry per stage, in order.
    #[must_use]
    pub fn stages(&self) -> &[StageReport] {
        &self.stages
    }

    /// The commands that failed, in the order the queues were applied.
    #[must_use]
    pub fn command_errors(&self) -> &[SystemCommandError] {
        &self.command_errors
    }

    /// The systems that were skipped because a resource they require did not exist when their wave started, in
    /// the order they would have run.
    #[must_use]
    pub fn skipped(&self) -> &[SkippedSystem] {
        &self.skipped
    }

    /// Whether every system ran and every command of every system succeeded.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.command_errors.is_empty() && self.skipped.is_empty()
    }
}

struct Stage {
    name: String,
    systems: Vec<System>,
}

/// Stages of systems, run in order; inside a stage, systems whose queries cannot interfere may run at the same
/// time.
///
/// * **Stages** run one after the other, in the order they were added. At the end of a stage the
///   [`Commands`] queues of its systems are applied, one queue after the other, in the order the systems were
///   added to the stage: a stage boundary is where spawned entities appear and despawned ones go.
/// * **Inside a stage** the result is the one you would get by running the systems one after the other in the
///   order they were added (commands aside). Two systems whose queries [conflict](crate::Access::is_compatible)
///   keep that order; two that do not may run at the same time on a [`ThreadPool`], since they touch different
///   data or only read it. Running with a pool, without one, or on a pool of one thread gives the same world.
/// * **How, without `unsafe`:** the systems of a stage are sorted into *waves* (a system goes into the wave after
///   the last earlier system it conflicts with, so the systems of one wave are pairwise compatible). For each
///   wave the world's columns are taken apart, every column being a separate object: a column that one system
///   changes goes to that system alone, a column that several systems only read goes to all of them as a shared
///   reference. Each system then runs as a job of [`ThreadPool::scope`] with its own columns. A wave with one
///   system runs on the calling thread.
#[derive(Default)]
pub struct Schedule {
    stages: Vec<Stage>,
}

impl Schedule {
    /// An empty schedule.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a stage after the existing ones.
    ///
    /// # Errors
    ///
    /// [`ScheduleError::DuplicateStage`].
    pub fn add_stage(&mut self, name: impl Into<String>) -> Result<&mut Self, ScheduleError> {
        let name = name.into();
        if self.stages.iter().any(|stage| stage.name == name) {
            return Err(ScheduleError::DuplicateStage(name));
        }
        self.stages.push(Stage {
            name,
            systems: Vec::new(),
        });
        Ok(self)
    }

    /// Adds a system to the end of a stage. The system is a function (or closure) of [`SystemParam`]s, named
    /// after its type.
    ///
    /// # Errors
    ///
    /// [`ScheduleError::UnknownStage`], [`ScheduleError::System`] if the function's parameters conflict.
    ///
    /// [`SystemParam`]: crate::SystemParam
    pub fn add_system<Marker>(
        &mut self,
        stage: &str,
        system: impl IntoSystem<Marker>,
    ) -> Result<&mut Self, ScheduleError> {
        let system = system.into_system()?;
        self.push(stage, system)
    }

    /// Like [`add_system`](Self::add_system), with a name for reports and messages.
    ///
    /// # Errors
    ///
    /// The errors of [`add_system`](Self::add_system).
    pub fn add_named_system<Marker>(
        &mut self,
        stage: &str,
        name: impl Into<String>,
        system: impl IntoSystem<Marker>,
    ) -> Result<&mut Self, ScheduleError> {
        let system = system.into_system()?.named(name);
        self.push(stage, system)
    }

    /// Adds a system that takes `&mut World` (see [`System::exclusive`]) to the end of `stage`.
    ///
    /// # Errors
    ///
    /// [`ScheduleError::UnknownStage`].
    pub fn add_exclusive_system(
        &mut self,
        stage: &str,
        name: impl Into<String>,
        function: impl FnMut(&mut World) + Send + 'static,
    ) -> Result<&mut Self, ScheduleError> {
        self.push(stage, System::exclusive(name, function))
    }

    /// Adds the exclusive system `transform_propagation` to the end of `stage`: it calls
    /// [`World::propagate_transforms`], so that every system added after it sees up-to-date
    /// [`GlobalTransform`](crate::GlobalTransform)s.
    ///
    /// # Errors
    ///
    /// [`ScheduleError::UnknownStage`].
    pub fn add_transform_propagation(&mut self, stage: &str) -> Result<&mut Self, ScheduleError> {
        self.add_exclusive_system(stage, "transform_propagation", |world| {
            // The only error is another type registered under the name of `GlobalTransform`; then there is
            // nothing to propagate into.
            let _ = world.propagate_transforms();
        })
    }

    fn push(&mut self, stage: &str, system: System) -> Result<&mut Self, ScheduleError> {
        let stage = self
            .stages
            .iter_mut()
            .find(|candidate| candidate.name == stage)
            .ok_or_else(|| ScheduleError::UnknownStage(stage.to_owned()))?;
        stage.systems.push(system);
        Ok(self)
    }

    /// The names of the stages, in order.
    #[must_use]
    pub fn stage_names(&self) -> Vec<&str> {
        self.stages
            .iter()
            .map(|stage| stage.name.as_str())
            .collect()
    }

    /// The number of systems in all stages.
    #[must_use]
    pub fn system_count(&self) -> usize {
        self.stages.iter().map(|stage| stage.systems.len()).sum()
    }

    /// The waves of a stage as the names of their systems, in the order they run; the systems of a wave may run
    /// at the same time. `None` if there is no such stage.
    #[must_use]
    pub fn waves(&self, stage: &str) -> Option<Vec<Vec<&str>>> {
        let stage = self
            .stages
            .iter()
            .find(|candidate| candidate.name == stage)?;
        Some(
            wave_indices(&stage.systems)
                .into_iter()
                .map(|wave| {
                    wave.into_iter()
                        .map(|index| stage.systems[index].name())
                        .collect()
                })
                .collect(),
        )
    }

    /// Runs every stage on `world`, in order, applying the commands of each stage when it ends. With a pool the
    /// systems of a wave run as its jobs; without one they run on the calling thread. The world is the same
    /// either way.
    ///
    /// If a system panics the panic is passed on and the world may be left half updated.
    pub fn run(
        &mut self,
        world: &mut World,
        frame: &FrameContext,
        pool: Option<&ThreadPool>,
    ) -> ScheduleReport {
        let mut report = ScheduleReport::default();
        for system in self.stages.iter().flat_map(|stage| &stage.systems) {
            system.inner.ensure(&mut world.resources);
        }
        world.begin_frame_events();
        for stage in &mut self.stages {
            let waves = wave_indices(&stage.systems);
            let mut queues: Vec<Commands> = stage.systems.iter().map(|_| Commands::new()).collect();
            for wave in &waves {
                let mut jobs: Vec<Job<'_>> = stage
                    .systems
                    .iter_mut()
                    .zip(queues.iter_mut())
                    .enumerate()
                    .filter(|(index, _)| wave.contains(index))
                    .map(|(_, (system, commands))| Job { system, commands })
                    .collect();
                run_wave(
                    world,
                    &mut jobs,
                    frame,
                    pool,
                    &stage.name,
                    &mut report.skipped,
                );
            }
            // The sync point of the stage.
            for (system, queue) in stage.systems.iter().zip(queues.iter_mut()) {
                if queue.is_empty() {
                    continue;
                }
                let applied = queue.apply(world);
                for error in applied.errors() {
                    report.command_errors.push(SystemCommandError {
                        system: system.name().to_owned(),
                        error: CommandError {
                            index: error.index,
                            failure: clone_failure(&error.failure),
                        },
                    });
                }
            }
            world.publish_forwarded_events();
            report.stages.push(StageReport {
                name: stage.name.clone(),
                systems: stage.systems.len(),
                waves: waves.len(),
            });
        }
        report
    }
}

fn clone_failure(failure: &crate::commands::CommandFailure) -> crate::commands::CommandFailure {
    use crate::commands::CommandFailure;
    match failure {
        CommandFailure::Scene(error) => CommandFailure::Scene(error.clone()),
        CommandFailure::TargetNotSpawned => CommandFailure::TargetNotSpawned,
    }
}

/// Sorts the systems of a stage into waves: a system goes into the wave after the last earlier system it
/// conflicts with, so the systems of one wave are pairwise compatible and conflicting ones keep their order.
fn wave_indices(systems: &[System]) -> Vec<Vec<usize>> {
    let mut wave_of: Vec<usize> = Vec::with_capacity(systems.len());
    let mut waves: Vec<Vec<usize>> = Vec::new();
    for (index, system) in systems.iter().enumerate() {
        let wave = (0..index)
            .filter(|&earlier| !systems[earlier].is_compatible(system))
            .map(|earlier| wave_of[earlier] + 1)
            .max()
            .unwrap_or(0);
        wave_of.push(wave);
        if waves.len() == wave {
            waves.push(Vec::new());
        }
        waves[wave].push(index);
    }
    waves
}

struct Job<'a> {
    system: &'a mut System,
    commands: &'a mut Commands,
}

/// The columns of one archetype for every query parameter that takes part in it.
fn split_archetype<'w>(
    archetype: &'w mut Archetype,
    plans: &[Vec<Option<Vec<ColumnNeed>>>],
    feeds: &mut [Vec<Vec<ColumnSet<'w>>>],
) {
    let Archetype {
        components,
        columns,
        entities,
    } = archetype;
    let components: &'w [ComponentId] = components;
    let entities: &'w [Entity] = entities;
    let mut slots: Vec<ColumnRef<'w>> = columns
        .iter_mut()
        .map(|column| ColumnRef::Unique(&mut **column))
        .collect();
    for (system, plan) in plans.iter().enumerate() {
        for (param, needs) in plan.iter().enumerate() {
            let Some(needs) = needs else { continue };
            let mut taken: Vec<ColumnRef<'w>> = slots.iter().map(|_| ColumnRef::Taken).collect();
            for need in needs {
                let Ok(index) = components.binary_search(&need.component) else {
                    continue;
                };
                let slot = std::mem::replace(&mut slots[index], ColumnRef::Taken);
                if need.write {
                    let ColumnRef::Unique(column) = slot else {
                        unreachable!("systems of one wave never change what another uses");
                    };
                    taken[index] = ColumnRef::Unique(column);
                } else {
                    let shared: &'w dyn crate::column::Column = match slot {
                        ColumnRef::Unique(column) => column,
                        ColumnRef::Shared(column) => column,
                        ColumnRef::Taken => {
                            unreachable!("systems of one wave never change what another uses")
                        }
                    };
                    slots[index] = ColumnRef::Shared(shared);
                    taken[index] = ColumnRef::Shared(shared);
                }
            }
            feeds[system][param].push(ColumnSet {
                components,
                columns: taken,
                entities,
                this_run: 0,
                last_run: 0,
            });
        }
    }
}

/// Runs the systems of one wave, which are pairwise compatible.
fn run_wave(
    world: &mut World,
    all_jobs: &mut [Job<'_>],
    frame: &FrameContext,
    pool: Option<&ThreadPool>,
    stage: &str,
    skipped: &mut Vec<SkippedSystem>,
) {
    // An exclusive system is alone in its wave and gets the world itself.
    if let [job] = all_jobs
        && let Some(function) = job.system.exclusive.as_mut()
    {
        function(world);
        return;
    }
    let mut jobs: Vec<&mut Job<'_>> = Vec::with_capacity(all_jobs.len());
    for job in all_jobs.iter_mut() {
        let missing = job.system.missing(&world.resources);
        if missing.is_empty() {
            jobs.push(job);
        } else {
            skipped.push(SkippedSystem {
                stage: stage.to_owned(),
                system: job.system.name().to_owned(),
                missing,
            });
        }
    }
    {
        let prepare = Prepare(&world.components);
        for job in &mut jobs {
            job.system.inner.refresh(&prepare);
        }
    }
    // Every run gets a tick of its own, in the order the systems run in, so what one system changes is newer than
    // what ran before it and older than what runs after it (see `Tick`).
    let this_runs: Vec<u64> = jobs
        .iter()
        .map(|_| {
            let tick = world.change_tick;
            world.change_tick += 1;
            tick
        })
        .collect();
    let mut feeds: Vec<Vec<Vec<ColumnSet<'_>>>> = jobs
        .iter()
        .map(|job| {
            (0..job.system.inner.param_count())
                .map(|_| Vec::new())
                .collect()
        })
        .collect();
    for archetype in world.archetypes.as_mut_slice() {
        if archetype.entities.is_empty() {
            continue;
        }
        let plans: Vec<Vec<Option<Vec<ColumnNeed>>>> = {
            let view = ArchetypeView(&archetype.components);
            jobs.iter()
                .map(|job| job.system.inner.plan(&view))
                .collect()
        };
        if plans.iter().flatten().all(Option::is_none) {
            continue;
        }
        split_archetype(archetype, &plans, &mut feeds);
    }
    let hierarchy = HierarchyView::new(&world.slots, &world.roots);
    let accesses: Vec<&ResourceAccess> = jobs.iter().map(|job| &job.system.resources).collect();
    let resource_feeds = split_resources(&mut world.resources, &accesses);
    let frame = *frame;
    let runs: Vec<(
        &mut &mut Job<'_>,
        Vec<Vec<ColumnSet<'_>>>,
        ResourceFeed<'_>,
        u64,
    )> = jobs
        .iter_mut()
        .zip(feeds)
        .zip(resource_feeds)
        .zip(this_runs)
        .map(|(((job, feed), resources), this_run)| (job, feed, resources, this_run))
        .collect();
    match pool {
        Some(pool) if runs.len() > 1 => pool.scope(|scope| {
            for (job, feed, resources, this_run) in runs {
                scope.spawn(move || {
                    job.system
                        .inner
                        .run(feed, resources, hierarchy, frame, job.commands, this_run);
                });
            }
        }),
        _ => {
            for (job, feed, resources, this_run) in runs {
                job.system
                    .inner
                    .run(feed, resources, hierarchy, frame, job.commands, this_run);
            }
        }
    }
}
