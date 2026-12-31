//! The fixed-step clock of a scene.
//!
//! Time is counted in whole nanoseconds, so the same deltas always give the same steps.

use std::num::NonZeroU32;
use std::time::Duration;

/// One sixtieth of a second.
const DEFAULT_STEP: u64 = 16_666_667;
const DEFAULT_MAX_STEPS: NonZeroU32 = NonZeroU32::new(8).unwrap();

pub(super) struct FixedClock {
    /// The length of a step, never zero.
    step: u64,
    /// The time that has not filled a step yet.
    left: u64,
    /// The time of all the steps taken.
    elapsed: u64,
    pub(super) max_steps: NonZeroU32,
}

impl Default for FixedClock {
    fn default() -> Self {
        Self {
            step: DEFAULT_STEP,
            left: 0,
            elapsed: 0,
            max_steps: DEFAULT_MAX_STEPS,
        }
    }
}

impl FixedClock {
    pub(super) fn step(&self) -> Duration {
        Duration::from_nanos(self.step)
    }

    /// Changes the length of a step; `false` (and no change) for zero.
    pub(super) fn set_step(&mut self, step: Duration) -> bool {
        let step = u64::try_from(step.as_nanos()).unwrap_or(u64::MAX);
        if step != 0 {
            self.step = step;
        }
        step != 0
    }

    /// Adds `delta_seconds` and returns how many steps are due. Time beyond `max_steps` steps is dropped, so
    /// that a slow frame cannot make the next ones slower still. A negative or undefined delta adds nothing.
    pub(super) fn advance(&mut self, delta_seconds: f32) -> u32 {
        // The cast takes NaN and negative values to zero and saturates above.
        let delta = (f64::from(delta_seconds) * 1e9).round() as u64;
        self.left = self.left.saturating_add(delta);
        let filled = self.left / self.step;
        let max = self.max_steps.get();
        if filled > u64::from(max) {
            self.left %= self.step;
            max
        } else {
            self.left -= filled * self.step;
            filled as u32
        }
    }

    /// Counts one step and returns the time of all steps so far, in seconds.
    pub(super) fn count_step(&mut self) -> f64 {
        self.elapsed = self.elapsed.saturating_add(self.step);
        Duration::from_nanos(self.elapsed).as_secs_f64()
    }

    /// How far into the next step the clock is, from 0 to 1.
    pub(super) fn alpha(&self) -> f32 {
        (self.left as f64 / self.step as f64).min(1.0) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock(millis: u64) -> FixedClock {
        let mut clock = FixedClock::default();
        assert!(clock.set_step(Duration::from_millis(millis)));
        clock
    }

    #[test]
    fn time_is_saved_up_until_it_fills_a_step() {
        let mut clock = clock(20);
        assert_eq!(clock.advance(0.015), 0);
        assert_eq!(clock.alpha(), 0.75);
        assert_eq!(clock.advance(0.015), 1);
        assert_eq!(clock.alpha(), 0.5);
        assert_eq!(clock.advance(0.05), 3);
        assert!(clock.alpha() < 1e-6, "only the rounding of 0.05 is left");
    }

    #[test]
    fn a_frame_as_long_as_a_step_gives_one_step() {
        for hertz in [30_u16, 50, 60, 120, 144] {
            let mut clock = FixedClock::default();
            assert!(clock.set_step(Duration::from_secs(1) / u32::from(hertz)));
            let delta = 1.0 / f32::from(hertz);
            for frame in 0..1_000 {
                assert_eq!(clock.advance(delta), 1, "{hertz} Hz, frame {frame}");
            }
        }
    }

    #[test]
    fn a_slow_frame_is_capped_and_odd_deltas_add_nothing() {
        let mut clock = clock(10);
        assert_eq!(clock.advance(5.0), 8);
        assert_eq!(clock.advance(0.0), 0, "the rest was dropped");
        for delta in [f32::NAN, -1.0, f32::NEG_INFINITY] {
            assert_eq!(clock.advance(delta), 0);
        }
        assert_eq!(clock.advance(f32::INFINITY), 8);
        assert!(!clock.set_step(Duration::ZERO));
        assert_eq!(clock.step(), Duration::from_millis(10));
    }
}
