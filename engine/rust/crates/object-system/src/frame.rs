//! The time information a scene gets for one update.

use ccore::types::FrameNumber;

/// What [`Scene::update`](crate::Scene::update) is told about the frame it runs in.
///
/// It is plain data, made by the caller of the update (the runtime's frame loop, the editor's play mode, a
/// test), so a scene never reads a clock by itself and updates are repeatable.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct FrameContext {
    /// The number of the frame, counted from 0.
    pub frame: FrameNumber,
    /// The seconds since the previous frame.
    pub delta_seconds: f32,
    /// The seconds since the first frame.
    pub elapsed_seconds: f64,
}

impl FrameContext {
    /// A context for frame `frame` with the given times.
    #[must_use]
    pub const fn new(frame: FrameNumber, delta_seconds: f32, elapsed_seconds: f64) -> Self {
        Self {
            frame,
            delta_seconds,
            elapsed_seconds,
        }
    }

    /// The context of the frame after this one, `delta_seconds` later.
    #[must_use]
    pub fn next(&self, delta_seconds: f32) -> Self {
        Self {
            frame: self.frame.next(),
            delta_seconds,
            elapsed_seconds: self.elapsed_seconds + f64::from(delta_seconds),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_advances_the_frame_and_the_clock() {
        let first = FrameContext::default();
        let second = first.next(0.5).next(0.25);
        assert_eq!(second.frame, FrameNumber::new(2));
        assert_eq!(second.delta_seconds, 0.25);
        assert_eq!(second.elapsed_seconds, 0.75);
    }
}
