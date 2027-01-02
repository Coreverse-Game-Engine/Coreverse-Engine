//! The profiler object and the zone guard.

use std::cell::RefCell;
use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use platform::time::TimeSource;

use crate::buffer::ThreadBuffer;
use crate::config::ProfilerConfig;
use crate::event::{Capture, Event, EventKind};
use crate::frame::Frame;
use crate::name::NameId;

const ENABLED: bool = cfg!(feature = "enabled");

/// The buffers of a profiler, one per thread that recorded into it.
#[derive(Default)]
struct Registry {
    buffers: Mutex<Vec<Arc<ThreadBuffer>>>,
    next_thread: AtomicU64,
}

impl Registry {
    fn buffers(&self) -> MutexGuard<'_, Vec<Arc<ThreadBuffer>>> {
        self.buffers.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a thread remembers about one profiler it recorded into.
struct Local {
    registry: Weak<Registry>,
    buffer: Arc<ThreadBuffer>,
}

thread_local! {
    static LOCALS: RefCell<Vec<Local>> = const { RefCell::new(Vec::new()) };
}

fn nanos(time: Duration) -> u64 {
    u64::try_from(time.as_nanos()).unwrap_or(u64::MAX)
}

/// The monotonic clock of the system, with an origin the profiler knows, so
/// that an [`Instant`] can be turned into its time exactly.
struct Monotonic(Instant);

impl TimeSource for Monotonic {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

/// The next frame boundary: its number and where its frame started.
struct FrameMark {
    number: u64,
    start_ns: u64,
}

/// Records zones, instant events and counters from any thread. See the
/// [crate documentation](crate).
pub struct Profiler {
    registry: Arc<Registry>,
    recording: AtomicBool,
    events_per_thread: usize,
    time: Box<dyn TimeSource + Send + Sync>,
    frame: Mutex<FrameMark>,
    /// One moment both as an `Instant` and as a reading of `time`.
    anchor: (Instant, u64),
}

impl Profiler {
    /// A profiler that reads the monotonic clock of the system.
    #[must_use]
    pub fn new(config: ProfilerConfig) -> Self {
        let origin = Instant::now();
        Self::build(config, Box::new(Monotonic(origin)), (origin, 0))
    }

    /// A profiler that reads `time`, for example a
    /// [`ManualClock`](platform::time::ManualClock) in a test.
    #[must_use]
    pub fn with_time_source(
        config: ProfilerConfig,
        time: impl TimeSource + Send + Sync + 'static,
    ) -> Self {
        let anchor = (Instant::now(), nanos(time.now()));
        Self::build(config, Box::new(time), anchor)
    }

    fn build(
        config: ProfilerConfig,
        time: Box<dyn TimeSource + Send + Sync>,
        anchor: (Instant, u64),
    ) -> Self {
        let frame = Mutex::new(FrameMark {
            number: 0,
            start_ns: nanos(time.now()),
        });
        Self {
            frame,
            registry: Arc::default(),
            recording: AtomicBool::new(config.recording()),
            events_per_thread: config.events_per_thread(),
            time,
            anchor,
        }
    }

    /// Whether calls record. Always `false` without the feature `enabled`.
    #[must_use]
    #[inline]
    pub fn is_recording(&self) -> bool {
        ENABLED && self.recording.load(Ordering::Relaxed)
    }

    /// Switches recording on or off. A zone that started while recording was
    /// on is still recorded when it ends.
    pub fn set_recording(&self, recording: bool) {
        self.recording.store(recording, Ordering::Relaxed);
    }

    /// Starts a zone; it ends when the returned guard is dropped. For a fixed
    /// name the macro [`zone!`](crate::zone) is shorter.
    #[inline]
    pub fn zone(&self, name: NameId) -> ZoneGuard<'_> {
        self.zone_with(|| name)
    }

    /// Like [`Self::zone`], but asks for the name only when recording is on.
    #[inline]
    pub fn zone_with(&self, name: impl FnOnce() -> NameId) -> ZoneGuard<'_> {
        ZoneGuard {
            open: self.is_recording().then(|| OpenZone {
                profiler: self,
                name: name(),
                start_ns: nanos(self.time.now()),
            }),
            not_send: PhantomData,
        }
    }

    /// Records a zone that was timed elsewhere, on the calling thread.
    ///
    /// For a profiler made with [`Self::new`] `started` is placed exactly. With
    /// [`Self::with_time_source`] it is placed relative to the moment the
    /// profiler was made, which is only meaningful for a source that runs like
    /// the system clock. A `started` before the origin counts as the origin.
    pub fn record_zone(&self, name: NameId, started: Instant, duration: Duration) {
        if self.is_recording() {
            let (anchor, anchor_ns) = self.anchor;
            let time_ns = match started.checked_duration_since(anchor) {
                Some(after) => anchor_ns.saturating_add(nanos(after)),
                None => anchor_ns.saturating_sub(nanos(anchor.duration_since(started))),
            };
            self.record(Event {
                name,
                time_ns,
                kind: EventKind::Zone {
                    duration_ns: nanos(duration),
                },
            });
        }
    }

    /// Records something that happened now.
    #[inline]
    pub fn instant(&self, name: NameId) {
        if self.is_recording() {
            let time_ns = nanos(self.time.now());
            self.record(Event {
                name,
                time_ns,
                kind: EventKind::Instant,
            });
        }
    }

    /// Records the current value of a counter.
    #[inline]
    pub fn counter(&self, name: NameId, value: f64) {
        if self.is_recording() {
            let time_ns = nanos(self.time.now());
            self.record(Event {
                name,
                time_ns,
                kind: EventKind::Counter { value },
            });
        }
    }

    /// Names the calling thread in captures. Without it the name the thread was
    /// spawned with is used, or `thread-N`. Works while recording is off.
    pub fn set_thread_name(&self, name: &str) {
        if ENABLED {
            self.with_buffer(|buffer| buffer.set_name(name));
        }
    }

    /// Takes everything recorded since the previous drain. May be called while
    /// other threads record; a zone that is still open shows up in a later
    /// drain.
    #[must_use]
    pub fn drain(&self) -> Capture {
        let mut capture = Capture::default();
        self.registry.buffers().retain(|buffer| {
            // A count of one means the thread has exited. Read it before
            // taking the events: such a thread cannot add any more.
            let alive = Arc::strong_count(buffer) > 1;
            capture.threads.extend(buffer.take());
            alive
        });
        capture.threads.sort_by_key(|thread| thread.thread);
        capture
    }

    /// Ends the current frame: drains like [`Self::drain`] and returns what was
    /// recorded since the previous boundary. Call it once per frame, from one
    /// place, **after** the zones that should belong to the frame have ended.
    ///
    /// Returns `None` when recording is off and there is nothing left to hand
    /// out. The boundary moves all the same, so the first frame after recording
    /// is switched on does not stretch over the time it was off.
    ///
    /// `end_frame` and `drain` take the events out, so a profiler whose frames
    /// are collected should not also be drained directly.
    #[must_use]
    pub fn end_frame(&self) -> Option<Frame> {
        // Held while draining, so concurrent calls give frames in order.
        let mut mark = self.frame.lock().unwrap_or_else(PoisonError::into_inner);
        let number = mark.number;
        let start_ns = mark.start_ns;
        let end_ns = nanos(self.time.now());
        mark.number += 1;
        mark.start_ns = end_ns;
        let capture = self.drain();
        (self.is_recording() || !capture.threads.is_empty()).then_some(Frame {
            number,
            start_ns,
            end_ns,
            capture,
        })
    }

    fn record(&self, event: Event) {
        self.with_buffer(|buffer| buffer.push(event));
    }

    /// Runs `f` on the calling thread's buffer, making the buffer first if
    /// needed. Does nothing while the thread is shutting down.
    fn with_buffer(&self, f: impl FnOnce(&ThreadBuffer)) {
        // An error means the thread local is already destroyed: the event is
        // lost, which is better than a panic inside a destructor.
        let _ = LOCALS.try_with(|locals| {
            let Ok(mut locals) = locals.try_borrow_mut() else {
                return;
            };
            let own = Arc::as_ptr(&self.registry);
            // The `Weak` keeps the allocation, so the address cannot belong to
            // another profiler while the entry exists.
            if let Some(local) = locals.iter().find(|l| l.registry.as_ptr() == own) {
                f(&local.buffer);
                return;
            }
            locals.retain(|l| l.registry.strong_count() > 0);
            let buffer = self.register();
            f(&buffer);
            locals.push(Local {
                registry: Arc::downgrade(&self.registry),
                buffer,
            });
        });
    }

    fn register(&self) -> Arc<ThreadBuffer> {
        let id = self.registry.next_thread.fetch_add(1, Ordering::Relaxed);
        let name = thread::current()
            .name()
            .map_or_else(|| format!("thread-{id}"), str::to_owned);
        let buffer = Arc::new(ThreadBuffer::new(id, name, self.events_per_thread));
        self.registry.buffers().push(Arc::clone(&buffer));
        buffer
    }
}

impl fmt::Debug for Profiler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Profiler")
            .field("recording", &self.is_recording())
            .field("events_per_thread", &self.events_per_thread)
            .finish_non_exhaustive()
    }
}

struct OpenZone<'a> {
    profiler: &'a Profiler,
    name: NameId,
    start_ns: u64,
}

/// An open zone; dropping it records the zone. It stays on the thread that
/// made it, because the zone belongs to that thread.
///
/// ```compile_fail
/// fn send<T: Send>() {}
/// send::<profiler::ZoneGuard<'static>>();
/// ```
#[must_use = "the zone ends as soon as the guard is dropped"]
pub struct ZoneGuard<'a> {
    open: Option<OpenZone<'a>>,
    not_send: PhantomData<*const ()>,
}

impl Drop for ZoneGuard<'_> {
    fn drop(&mut self) {
        if let Some(zone) = self.open.take() {
            let end_ns = nanos(zone.profiler.time.now());
            zone.profiler.record(Event {
                name: zone.name,
                time_ns: zone.start_ns,
                kind: EventKind::Zone {
                    duration_ns: end_ns.saturating_sub(zone.start_ns),
                },
            });
        }
    }
}

impl fmt::Debug for ZoneGuard<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZoneGuard")
            .field("name", &self.open.as_ref().map(|zone| zone.name.name()))
            .finish_non_exhaustive()
    }
}
