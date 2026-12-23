//! The two judgements about a running window: is its page stuck, and has everything been well for
//! long enough. Kept apart from the timers that ask so they can be tested.

use std::time::{Duration, Instant};

/// Decides when the play page has stopped answering. Counts its own ticks instead of comparing
/// clock times: after the computer wakes, or its clock is set, the page gets the same time to
/// answer as always, and a game is never thrown away for a jump.
#[derive(Debug, Default)]
pub struct StuckPageWatch {
    last_alive: u64,
    page: GamePage,
    missed: u32,
    /// The page was opened again and has not answered yet.
    fresh: bool,
}

/// What the window can say about its game page.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum GamePage {
    /// Its event stream is open.
    Here,
    /// The window should show the game, but no page is there: it is still loading, or it crashed.
    Missing,
    /// The window shows Keeper.
    #[default]
    NotShown,
}

impl StuckPageWatch {
    pub const TICK: Duration = Duration::from_secs(2);
    /// The page sends a heartbeat every 2 seconds; 12 seconds without one mean it is stuck.
    const LIMIT: u32 = 6;
    /// A freshly opened page gets a little longer for its first heartbeat,
    const FRESH_LIMIT: u32 = 8;
    /// and a minute to load at all: on a slow computer it must not be opened again and again.
    const LOADING_LIMIT: u32 = 30;

    /// `last_alive` is 0 until a page has sent its first heartbeat.
    pub fn tick(&mut self, page: GamePage, last_alive: u64) -> bool {
        if page == GamePage::NotShown || last_alive == 0 || last_alive != self.last_alive {
            self.fresh = page == GamePage::NotShown;
            self.last_alive = last_alive;
            self.page = page;
            self.missed = 0;
            return false;
        }
        if page != self.page {
            self.page = page;
            self.missed = 0;
        }
        self.missed += 1;
        let limit = match (self.fresh, page) {
            (false, _) => Self::LIMIT,
            (true, GamePage::Missing) => Self::LOADING_LIMIT,
            (true, _) => Self::FRESH_LIMIT,
        };
        if self.missed < limit {
            return false;
        }
        self.missed = 0;
        self.fresh = true;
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
        use GamePage::{Here, NotShown};
        let mut w = StuckPageWatch::default();
        assert!((0..50).all(|_| !w.tick(Here, 0)), "no page yet");
        // The clock jumps by an hour while the page keeps answering.
        for t in [1_000, 3_000, 3_605_000, 3_607_000, 9_000] {
            assert!(!w.tick(Here, t));
        }
        // It stops: found after 12 seconds, and the new page gets 16 before the next try.
        let fired: Vec<i32> = (1..=14).filter(|_| w.tick(Here, 9_000)).collect();
        assert_eq!(fired, [6, 14]);
        // Closing the page, or a heartbeat, starts the count again.
        let mut w = StuckPageWatch::default();
        w.tick(Here, 5);
        for _ in 0..5 {
            assert!(!w.tick(Here, 5));
        }
        assert!(!w.tick(Here, 6));
        assert!((0..5).all(|_| !w.tick(Here, 6)));
        assert!(!w.tick(NotShown, 6));
        assert!((0..7).all(|_| !w.tick(Here, 6)));
        assert!(w.tick(Here, 6));
    }

    #[test]
    fn a_crashed_page_is_opened_again_but_keeper_and_slow_loading_are_left_alone() {
        use GamePage::{Here, Missing, NotShown};
        let fires = |w: &mut StuckPageWatch, page, alive, ticks| -> Vec<u32> {
            (1..=ticks).filter(|_| w.tick(page, alive)).collect()
        };
        // The page crashes while the game runs: opened again after 12 seconds.
        let mut w = StuckPageWatch::default();
        assert!(!w.tick(Here, 5));
        assert_eq!(fires(&mut w, Missing, 5, 6), [6]);
        // The new one gets a minute to load, and then its usual time to answer.
        assert!(fires(&mut w, Missing, 5, 29).is_empty());
        assert!(fires(&mut w, Here, 5, 7).is_empty());
        assert!(!w.tick(Here, 6));
        // It crashes again.
        assert_eq!(fires(&mut w, Missing, 6, 6), [6]);
        // The player stays in Keeper as long as they like, and the way back may be slow.
        assert!(!w.tick(Here, 7));
        assert!(fires(&mut w, NotShown, 7, 500).is_empty());
        assert_eq!(fires(&mut w, Missing, 7, 30), [30]);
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
