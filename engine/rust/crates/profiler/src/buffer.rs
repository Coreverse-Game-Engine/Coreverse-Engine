//! The buffer of one thread.
//!
//! Only its own thread writes to it, so the lock is contended only while a
//! drain takes the events out.

use std::mem;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::event::{Event, ThreadCapture};

struct Inner {
    name: String,
    events: Vec<Event>,
    dropped: u64,
}

pub(crate) struct ThreadBuffer {
    thread: u64,
    capacity: usize,
    inner: Mutex<Inner>,
}

impl ThreadBuffer {
    pub(crate) fn new(thread: u64, name: String, capacity: usize) -> Self {
        Self {
            thread,
            capacity,
            inner: Mutex::new(Inner {
                name,
                events: Vec::with_capacity(capacity),
                dropped: 0,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn push(&self, event: Event) {
        let mut inner = self.lock();
        if inner.events.len() < self.capacity {
            inner.events.push(event);
        } else {
            inner.dropped = inner.dropped.saturating_add(1);
        }
    }

    pub(crate) fn set_name(&self, name: &str) {
        name.clone_into(&mut self.lock().name);
    }

    /// Takes the events and the drop count, or `None` when there are neither.
    pub(crate) fn take(&self) -> Option<ThreadCapture> {
        {
            let inner = self.lock();
            if inner.events.is_empty() && inner.dropped == 0 {
                return None;
            }
        }
        // Allocated outside the lock, so the recording thread does not wait
        // for the allocator.
        let empty = Vec::with_capacity(self.capacity);
        let mut inner = self.lock();
        Some(ThreadCapture {
            thread: self.thread,
            name: inner.name.clone(),
            events: mem::replace(&mut inner.events, empty),
            dropped: mem::take(&mut inner.dropped),
        })
    }
}
