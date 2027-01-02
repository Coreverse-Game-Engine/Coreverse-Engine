//! The link to `threading`: what the jobs of a pool do, on the timeline.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use threading::{
    JobFinish, JobObserver, JobPriority, JobSteal, ThreadPool, WorkerSleep, WorkerStats, WorkerWake,
};

use crate::name::NameId;
use crate::profiler::Profiler;

/// Records the events of one pool: a zone per job (`<label> job`, with
/// `(high)` or `(low)` for those priorities), a zone per sleep
/// (`<label> sleep`) and an instant per steal (`<label> steal`), each on the
/// track of the thread it happened on.
///
/// Make one per pool, with a label that tells the pools apart, and give it to
/// [`PoolConfig::with_observer`](threading::PoolConfig::with_observer). An
/// observer makes the pool read the clock twice per job, also while the
/// profiler is not recording.
///
/// A sleep is recorded when it ends. Sleeping threads are idle, not busy, so
/// their zones usually lead the self time statistics; switch them off with
/// [`Self::with_sleeps`] if that is in the way.
///
/// ```
/// use std::sync::Arc;
/// use profiler::{PoolObserver, Profiler, ProfilerConfig};
/// use threading::{PoolConfig, ThreadPool, WorkerCount};
///
/// let profiler = Arc::new(Profiler::new(ProfilerConfig::new().with_recording(true)));
/// let pool = ThreadPool::new(
///     PoolConfig::new()
///         .with_workers(WorkerCount::Exact(1))
///         .with_observer(Arc::new(PoolObserver::new(Arc::clone(&profiler), "compute"))),
/// )?;
/// pool.spawn(|| ()).wait();
/// drop(pool);
/// # #[cfg(feature = "enabled")]
/// assert!(profiler.drain().event_count() > 0);
/// # Ok::<(), threading::ThreadingError>(())
/// ```
pub struct PoolObserver {
    profiler: Arc<Profiler>,
    high: NameId,
    normal: NameId,
    low: NameId,
    sleep: NameId,
    steal: NameId,
    sleeps: bool,
}

impl PoolObserver {
    /// An observer that records into `profiler`. The names are interned here,
    /// so the hooks do not have to.
    #[must_use]
    pub fn new(profiler: Arc<Profiler>, label: &str) -> Self {
        let name = |suffix: &str| NameId::intern(&format!("{label} {suffix}"));
        Self {
            profiler,
            high: name("job (high)"),
            normal: name("job"),
            low: name("job (low)"),
            sleep: name("sleep"),
            steal: name("steal"),
            sleeps: true,
        }
    }

    /// Sets whether sleeps are recorded. On by default.
    #[must_use]
    pub fn with_sleeps(mut self, sleeps: bool) -> Self {
        self.sleeps = sleeps;
        self
    }
}

impl JobObserver for PoolObserver {
    fn job_finished(&self, event: &JobFinish) {
        let name = match event.priority {
            JobPriority::High => self.high,
            JobPriority::Low => self.low,
            _ => self.normal,
        };
        self.profiler
            .record_zone(name, event.started, event.duration);
    }

    fn job_stolen(&self, _event: &JobSteal) {
        self.profiler.instant(self.steal);
    }

    // The hook is needed although it records nothing: the sleep is recorded
    // as one zone when it ends.
    fn worker_sleeping(&self, _event: &WorkerSleep) {}

    fn worker_woke(&self, event: &WorkerWake) {
        if self.sleeps && self.profiler.is_recording() {
            let now = Instant::now();
            let started = now.checked_sub(event.slept).unwrap_or(now);
            self.profiler.record_zone(self.sleep, started, event.slept);
        }
    }
}

impl fmt::Debug for PoolObserver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PoolObserver")
            .field("label", &self.normal.name())
            .field("sleeps", &self.sleeps)
            .finish_non_exhaustive()
    }
}

fn millis(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

/// Turns the statistics of a pool into counters: what happened **since the
/// previous sample**. Call [`Self::sample`] once per frame, before
/// [`Profiler::end_frame`].
///
/// The counters are `<label> jobs`, `<label> steals`, `<label> busy ms` and
/// `<label> slept ms`, summed over the workers and the helping threads. The two
/// times stay 0 unless the pool times its jobs (it does with an observer). A
/// job or a sleep counts in the sample after it **ends**.
#[derive(Debug)]
pub struct PoolSampler {
    jobs: NameId,
    steals: NameId,
    busy: NameId,
    slept: NameId,
    previous: WorkerStats,
}

impl PoolSampler {
    /// A sampler whose first sample counts from now.
    #[must_use]
    pub fn new(label: &str, pool: &ThreadPool) -> Self {
        let name = |suffix: &str| NameId::intern(&format!("{label} {suffix}"));
        Self {
            jobs: name("jobs"),
            steals: name("steals"),
            busy: name("busy ms"),
            slept: name("slept ms"),
            previous: pool.stats().total(),
        }
    }

    /// Records the counters. `pool` must be the pool given to [`Self::new`].
    /// While the profiler is not recording only the starting point moves.
    #[allow(clippy::cast_precision_loss)] // counts per frame are far below 2^52
    pub fn sample(&mut self, profiler: &Profiler, pool: &ThreadPool) {
        let now = pool.stats().total();
        let before = std::mem::replace(&mut self.previous, now);
        if !profiler.is_recording() {
            return;
        }
        profiler.counter(
            self.jobs,
            now.jobs_run.saturating_sub(before.jobs_run) as f64,
        );
        profiler.counter(self.steals, now.steals.saturating_sub(before.steals) as f64);
        profiler.counter(self.busy, millis(now.busy.saturating_sub(before.busy)));
        profiler.counter(self.slept, millis(now.slept.saturating_sub(before.slept)));
    }
}
