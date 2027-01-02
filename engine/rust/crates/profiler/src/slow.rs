//! Saving the last frames when a frame takes too long.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use crate::frame::FrameHistory;

/// Watches a [`FrameHistory`] and saves it as a Chrome trace when the newest
/// frame is slower than a threshold.
///
/// So that a slow stretch does not write a file for every frame, the next file
/// is only written as many frames later as the history has room for (at least
/// two), when it holds none of the frames of the last one. No more than
/// [`max_files`](Self::with_max_files) are written in total.
///
/// The file is written on the calling thread, which itself makes that frame
/// slow.
#[derive(Debug)]
pub struct SlowFrameCapture {
    threshold_ns: u64,
    directory: PathBuf,
    max_files: usize,
    written: usize,
    next_allowed: u64,
}

impl SlowFrameCapture {
    /// The default of [`Self::with_max_files`].
    pub const DEFAULT_MAX_FILES: usize = 8;

    /// Saves into `directory` when a frame takes **longer than** `threshold`.
    #[must_use]
    pub fn new(threshold: Duration, directory: impl Into<PathBuf>) -> Self {
        Self {
            threshold_ns: u64::try_from(threshold.as_nanos()).unwrap_or(u64::MAX),
            directory: directory.into(),
            max_files: Self::DEFAULT_MAX_FILES,
            written: 0,
            next_allowed: 0,
        }
    }

    /// Sets how many files this object writes at most.
    #[must_use]
    pub fn with_max_files(mut self, max_files: usize) -> Self {
        self.max_files = max_files;
        self
    }

    /// Call after each [`FrameHistory::push`]. Returns the file when one was
    /// written: `slow-frame-<number>.json`, replacing a file of that name from
    /// an earlier run.
    ///
    /// # Errors
    ///
    /// When the file cannot be written. That attempt counts like a written
    /// file, so a directory that cannot be written to does not give an error
    /// on every frame.
    pub fn check(&mut self, history: &FrameHistory) -> io::Result<Option<PathBuf>> {
        let Some(frame) = history.latest() else {
            return Ok(None);
        };
        if frame.duration_ns() <= self.threshold_ns
            || frame.number < self.next_allowed
            || self.written >= self.max_files
        {
            return Ok(None);
        }
        self.written += 1;
        let wait = u64::try_from(history.capacity().max(2)).unwrap_or(u64::MAX);
        self.next_allowed = frame.number.saturating_add(wait);
        let path = self
            .directory
            .join(format!("slow-frame-{}.json", frame.number));
        history.save_chrome_trace(&path)?;
        Ok(Some(path))
    }
}
