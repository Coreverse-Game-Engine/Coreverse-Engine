//! Export as Chrome Trace Event JSON, which <https://ui.perfetto.dev> and
//! `chrome://tracing` open.
//!
//! What is in a file:
//!
//! * one track per thread with its name; zones as spans, instant events as
//!   marks;
//! * one counter track per counter name;
//! * a track `frames` with one span per [`Frame`], when frames are exported;
//! * a mark `dropped events` (with the count) on a thread that lost events.
//!
//! Times are in microseconds with three decimals, so no nanosecond is lost.
//! A counter value that is not finite cannot be written in JSON and is left
//! out.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;

use crate::event::{Capture, EventKind};
use crate::frame::{Frame, FrameHistory};

const PROCESS_NAME: &str = "coreverse";
/// The track of the frames. Threads follow from 1.
const FRAME_TRACK: u64 = 0;

/// One entry of the file before it is written.
struct Entry<'a> {
    time_ns: u64,
    track: u64,
    what: What<'a>,
}

enum What<'a> {
    Zone { name: &'a str, duration_ns: u64 },
    Frame { number: u64, duration_ns: u64 },
    Instant { name: &'a str },
    Counter { name: &'a str, value: f64 },
    Dropped { count: u64 },
}

impl What<'_> {
    fn duration_ns(&self) -> u64 {
        match *self {
            Self::Zone { duration_ns, .. } | Self::Frame { duration_ns, .. } => duration_ns,
            _ => 0,
        }
    }
}

/// Nanoseconds as microseconds, without going through floating point.
struct Micros(u64);

impl std::fmt::Display for Micros {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{:03}", self.0 / 1000, self.0 % 1000)
    }
}

fn string(out: &mut impl Write, text: &str) -> io::Result<()> {
    serde_json::to_writer(out, text).map_err(io::Error::from)
}

#[derive(Default)]
struct Trace<'a> {
    /// `(track, name)`, each track once.
    tracks: Vec<(u64, &'a str)>,
    entries: Vec<Entry<'a>>,
}

impl<'a> Trace<'a> {
    fn track(&mut self, track: u64, name: &'a str) {
        match self.tracks.iter_mut().find(|(t, _)| *t == track) {
            // A later capture has the newer name of a renamed thread.
            Some(entry) => entry.1 = name,
            None => self.tracks.push((track, name)),
        }
    }

    /// Adds the events of a capture. Lost events are marked at `end_ns`, or at
    /// the last event of the thread when there is no frame to take it from.
    fn capture(&mut self, capture: &'a Capture, end_ns: Option<u64>) {
        for thread in &capture.threads {
            let track = thread.thread + 1;
            self.track(track, &thread.name);
            let mut last_ns = 0;
            for event in &thread.events {
                let name = event.name.name();
                let what = match event.kind {
                    EventKind::Zone { duration_ns } => What::Zone { name, duration_ns },
                    EventKind::Instant => What::Instant { name },
                    EventKind::Counter { value } if value.is_finite() => {
                        What::Counter { name, value }
                    }
                    EventKind::Counter { .. } => continue,
                };
                last_ns = last_ns.max(event.time_ns.saturating_add(what.duration_ns()));
                self.entries.push(Entry {
                    time_ns: event.time_ns,
                    track,
                    what,
                });
            }
            if thread.dropped > 0 {
                self.entries.push(Entry {
                    time_ns: end_ns.unwrap_or(last_ns),
                    track,
                    what: What::Dropped {
                        count: thread.dropped,
                    },
                });
            }
        }
    }

    fn frame(&mut self, frame: &'a Frame) {
        self.track(FRAME_TRACK, "frames");
        self.entries.push(Entry {
            time_ns: frame.start_ns,
            track: FRAME_TRACK,
            what: What::Frame {
                number: frame.number,
                duration_ns: frame.duration_ns(),
            },
        });
        self.capture(&frame.capture, Some(frame.end_ns));
    }

    fn write(mut self, out: &mut impl Write) -> io::Result<()> {
        // By start, and the longer span first, so that a parent comes before
        // the children that start with it. Stable, so a child recorded first
        // with the very same times is moved behind its parent by reversing.
        self.entries.reverse();
        self.entries.sort_by(|a, b| {
            a.time_ns
                .cmp(&b.time_ns)
                .then(b.what.duration_ns().cmp(&a.what.duration_ns()))
        });

        out.write_all(b"{\"displayTimeUnit\":\"ms\",\"traceEvents\":[\n")?;
        out.write_all(b"{\"ph\":\"M\",\"pid\":1,\"name\":\"process_name\",\"args\":{\"name\":")?;
        string(out, PROCESS_NAME)?;
        out.write_all(b"}}")?;
        for &(track, name) in &self.tracks {
            write!(
                out,
                ",\n{{\"ph\":\"M\",\"pid\":1,\"tid\":{track},\"name\":\"thread_name\",\"args\":{{\"name\":"
            )?;
            string(out, name)?;
            write!(
                out,
                "}}}},\n{{\"ph\":\"M\",\"pid\":1,\"tid\":{track},\"name\":\"thread_sort_index\",\"args\":{{\"sort_index\":{track}}}}}"
            )?;
        }
        for entry in &self.entries {
            write!(
                out,
                ",\n{{\"pid\":1,\"tid\":{},\"ts\":{},",
                entry.track,
                Micros(entry.time_ns)
            )?;
            match entry.what {
                What::Zone { name, duration_ns } => {
                    write!(
                        out,
                        "\"ph\":\"X\",\"dur\":{},\"name\":",
                        Micros(duration_ns)
                    )?;
                    string(out, name)?;
                }
                What::Frame {
                    number,
                    duration_ns,
                } => write!(
                    out,
                    "\"ph\":\"X\",\"dur\":{},\"name\":\"frame\",\"args\":{{\"number\":{number}}}",
                    Micros(duration_ns)
                )?,
                What::Instant { name } => {
                    out.write_all(b"\"ph\":\"i\",\"s\":\"t\",\"name\":")?;
                    string(out, name)?;
                }
                What::Counter { name, value } => {
                    out.write_all(b"\"ph\":\"C\",\"name\":")?;
                    string(out, name)?;
                    write!(out, ",\"args\":{{\"value\":{value}}}")?;
                }
                What::Dropped { count } => write!(
                    out,
                    "\"ph\":\"i\",\"s\":\"t\",\"name\":\"dropped events\",\"args\":{{\"count\":{count}}}"
                )?,
            }
            out.write_all(b"}")?;
        }
        out.write_all(b"\n]}\n")?;
        out.flush()
    }
}

/// Writes `path` through a temporary file next to it, so that a failed write
/// does not leave half a trace under that name.
fn save(path: &Path, trace: Trace<'_>) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let result = File::create(&temporary)
        .and_then(|file| trace.write(&mut BufWriter::new(file)))
        .and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        // The first error is the one to report.
        let _ = fs::remove_file(&temporary);
    }
    result
}

impl Capture {
    /// Writes the events as a Chrome trace. See [`crate::trace`].
    ///
    /// # Errors
    ///
    /// The error of `out`.
    pub fn write_chrome_trace(&self, mut out: impl Write) -> io::Result<()> {
        let mut trace = Trace::default();
        trace.capture(self, None);
        trace.write(&mut out)
    }

    /// Like [`Self::write_chrome_trace`] into a file, replacing it. Missing
    /// folders are made.
    ///
    /// # Errors
    ///
    /// When the file cannot be written; an existing file is then unchanged.
    pub fn save_chrome_trace(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let mut trace = Trace::default();
        trace.capture(self, None);
        save(path.as_ref(), trace)
    }
}

impl FrameHistory {
    fn trace(&self) -> Trace<'_> {
        let mut trace = Trace::default();
        for frame in self.frames() {
            trace.frame(frame);
        }
        trace
    }

    /// Writes all frames of the history as a Chrome trace. See
    /// [`crate::trace`].
    ///
    /// # Errors
    ///
    /// The error of `out`.
    pub fn write_chrome_trace(&self, mut out: impl Write) -> io::Result<()> {
        self.trace().write(&mut out)
    }

    /// Like [`Self::write_chrome_trace`] into a file, replacing it. Missing
    /// folders are made.
    ///
    /// # Errors
    ///
    /// When the file cannot be written; an existing file is then unchanged.
    pub fn save_chrome_trace(&self, path: impl AsRef<Path>) -> io::Result<()> {
        save(path.as_ref(), self.trace())
    }
}
