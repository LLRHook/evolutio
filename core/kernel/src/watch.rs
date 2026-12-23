//! The two judgements about a running window: is its page stuck, and has everything been well for
//! long enough. Kept apart from the timers that ask so they can be tested.

use std::time::{Duration, Instant};

/// Decides when the play page has stopped answering. Counts its own ticks instead of comparing
/// clock times: after the computer wakes, or its clock is set, the page gets the same time to
/// answer as always, and a game is never thrown away for a jump.
#[derive(Debug, Default)]
pub struct StuckPageWatch {
    last_alive: u64,
    missed: i32,
}

impl StuckPageWatch {
    pub const TICK: Duration = Duration::from_secs(2);
    /// The page sends a heartbeat every 2 seconds; 12 seconds without one mean it is stuck.
    const LIMIT: i32 = 6;
    /// Extra ticks a freshly opened page gets for its first heartbeat.
    const FRESH_PAGE: i32 = 2;

    /// `last_alive` is 0 until a page has sent its first heartbeat.
    pub fn tick(&mut self, connected: bool, last_alive: u64) -> bool {
        if !connected || last_alive == 0 || last_alive != self.last_alive {
            self.last_alive = last_alive;
            self.missed = 0;
            return false;
        }
        self.missed += 1;
        if self.missed < Self::LIMIT {
            return false;
        }
        self.missed = -Self::FRESH_PAGE;
        true
    }
}

/// Decides when a rebuilt core has proven itself: its page and its window loop both answered
/// without a break for `target`.
#[derive(Debug, Default)]
pub struct HealthyWatch {
    since: Option<Instant>,
}

impl HealthyWatch {
    pub fn tick(&mut self, page_ok: bool, loop_ok: bool, now: Instant, target: Duration) -> bool {
        if !(page_ok && loop_ok) {
            self.since = None;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        now.duration_since(since) >= target
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stuck_page_is_found_by_missed_heartbeats_and_not_by_the_clock() {
        let mut w = StuckPageWatch::default();
        assert!((0..50).all(|_| !w.tick(true, 0)), "no page yet");
        // The clock jumps by an hour while the page keeps answering.
        for t in [1_000, 3_000, 3_605_000, 3_607_000, 9_000] {
            assert!(!w.tick(true, t));
        }
        // It stops: found after 12 seconds, and the new page gets 16 before the next try.
        let fired: Vec<i32> = (1..=14).filter(|_| w.tick(true, 9_000)).collect();
        assert_eq!(fired, [6, 14]);
        // Closing the page, or a heartbeat, starts the count again.
        let mut w = StuckPageWatch::default();
        w.tick(true, 5);
        for _ in 0..5 {
            assert!(!w.tick(true, 5));
        }
        assert!(!w.tick(true, 6));
        assert!((0..5).all(|_| !w.tick(true, 6)));
        assert!(!w.tick(false, 6));
        assert!((0..5).all(|_| !w.tick(true, 6)));
        assert!(w.tick(true, 6));
    }

    #[test]
    fn healthy_needs_page_and_window_loop_without_a_break() {
        let (t0, target) = (Instant::now(), Duration::from_secs(300));
        let at = |s: u64| t0 + Duration::from_secs(s);
        for (page, window) in [(true, false), (false, true)] {
            let mut w = HealthyWatch::default();
            assert!(!w.tick(true, true, at(0), target));
            assert!(!w.tick(page, window, at(299), target));
            assert!(!w.tick(true, true, at(300), target));
            assert!(!w.tick(true, true, at(599), target));
            assert!(w.tick(true, true, at(600), target));
        }
    }
}
