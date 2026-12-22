//! Tells when to report something that may happen very often.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Counts events of `N` kinds and says when to report them: the first one at
/// once, the next ones together and at most once per interval. Without it,
/// whoever causes the events could flood the logs.
#[derive(Debug)]
pub struct Throttle<const N: usize> {
    every: Duration,
    state: Mutex<State<N>>,
}

#[derive(Debug)]
struct State<const N: usize> {
    reported: Option<Instant>,
    pending: [u64; N],
}

impl<const N: usize> Throttle<N> {
    /// Reports at most once per `every`.
    #[must_use]
    pub const fn new(every: Duration) -> Self {
        Self {
            every,
            state: Mutex::new(State {
                reported: None,
                pending: [0; N],
            }),
        }
    }

    /// Adds `events` that happened at `now`. Returns what to report: all the
    /// events since the last report, these included, or `None` if it is too
    /// soon. What is pending waits for the next event.
    pub fn record(&self, events: [u64; N], now: Instant) -> Option<[u64; N]> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        for (pending, new) in state.pending.iter_mut().zip(events) {
            *pending += new;
        }
        let too_soon = state
            .reported
            .is_some_and(|last| now.saturating_duration_since(last) < self.every);
        if too_soon {
            return None;
        }
        state.reported = Some(now);
        Some(std::mem::replace(&mut state.pending, [0; N]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_event_is_reported_and_the_next_ones_together() {
        let throttle = Throttle::new(Duration::from_mins(1));
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(throttle.record([1, 0], at(0)), Some([1, 0]));
        assert_eq!(throttle.record([1, 0], at(0)), None);
        assert_eq!(throttle.record([0, 1], at(59)), None);
        assert_eq!(throttle.record([2, 0], at(60)), Some([3, 1]));
        // The interval starts again with each report.
        assert_eq!(throttle.record([0, 1], at(119)), None);
        assert_eq!(throttle.record([0, 1], at(500)), Some([0, 2]));
    }
}
