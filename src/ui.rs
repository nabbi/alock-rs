//! Authentication state shared by the renderer and the event loop.

use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Typing,
    Checking,
    Denied,
}

/// Brute-force throttling. Times are milliseconds since the locker started.
///
/// The first `THROTTLE_AFTER` failures only get the usual `DENIED_MS`
/// feedback. From there on, every failure pushes the next attempt back by
/// `THROTTLE_BASE_MS`, doubled per further failure, up to `THROTTLE_MAX_MS`
/// -- the ten minutes pam_faillock uses by default. Once that cap is reached
/// (`HARD_AFTER` failures), at most `MAX_PER_HOUR` failures may happen in
/// any rolling hour: the next attempt waits until the oldest of those three
/// leaves the window.
///
/// The counters live in this process only. They clear when the locker
/// exits -- a power off, or any way of ending the X session, which unlocks
/// the screen anyway. This throttles the keyboard in front of the screen;
/// it does not replace pam_faillock(8), which also counts attempts made
/// from other doors and survives reboots.
pub const THROTTLE_AFTER: u32 = 5;
/// Delay before the attempt after the `THROTTLE_AFTER`-th failure.
pub const THROTTLE_BASE_MS: u64 = 10_000;
/// The doubling backoff stops growing here: ten minutes.
pub const THROTTLE_MAX_MS: u64 = 600_000;
/// Total failures from which the per-hour cap takes over. With a 10 s base
/// the doubling reaches the cap at failure `THROTTLE_AFTER + 6`; the next
/// failure switches to the window.
pub const HARD_AFTER: u32 = 12;
/// Failures allowed in any rolling hour once the cap is active.
pub const MAX_PER_HOUR: usize = 3;
pub const HOUR_MS: u64 = 3_600_000;

pub struct Ui {
    /// Number of characters typed (never the characters themselves).
    pub len: usize,
    pub phase: Phase,
    /// Latest PAM info/error text, e.g. "Place your finger on the reader".
    pub message: Option<String>,
    /// Bumped on every accepted key, drives the console flash.
    pub keypresses: u64,
    pub denied_until: u64,
    /// Caps Lock is on, so the theme can warn before a password is rejected.
    pub caps: bool,
    /// Failed and timed-out attempts since the locker started.
    pub failures: u32,
    /// Time before which no new attempt may start; 0 when none is pending.
    pub wait_until: u64,
    /// Failure times within the last hour, oldest first.
    recent: VecDeque<u64>,
    /// Seconds-remaining value last shown in the cooldown message.
    wait_shown: Option<u64>,
}

impl Ui {
    pub fn new() -> Self {
        Ui {
            len: 0,
            phase: Phase::Idle,
            message: None,
            keypresses: 0,
            denied_until: 0,
            caps: false,
            failures: 0,
            wait_until: 0,
            recent: VecDeque::new(),
            wait_shown: None,
        }
    }

    pub fn denied(&self, t: u64) -> bool {
        self.phase == Phase::Denied && t < self.denied_until
    }

    /// Record a failed (or timed-out) attempt and set how long the next one
    /// must wait. Callers show [`Ui::wait_message`] afterwards.
    pub fn record_failure(&mut self, t: u64) {
        self.failures = self.failures.saturating_add(1);
        self.recent.push_back(t);
        while self.recent.front().is_some_and(|&f| t - f >= HOUR_MS) {
            self.recent.pop_front();
        }
        let backoff = if self.failures >= THROTTLE_AFTER {
            let shift = (self.failures - THROTTLE_AFTER).min(24);
            THROTTLE_BASE_MS
                .saturating_mul(1u64 << shift)
                .min(THROTTLE_MAX_MS)
        } else {
            0
        };
        // Past the backoff cap, keep at most MAX_PER_HOUR failures per
        // rolling hour: wait until the oldest of them leaves the window.
        let window = if self.failures >= HARD_AFTER && self.recent.len() >= MAX_PER_HOUR {
            self.recent[0] + HOUR_MS - t
        } else {
            0
        };
        self.wait_until = t + backoff.max(window);
        self.wait_shown = None;
    }

    /// The cooldown message for time `t`, or `None` when no wait is pending.
    pub fn wait_message(&self, t: u64) -> Option<String> {
        if self.wait_until <= t {
            return None;
        }
        Some(format!(
            "Too many failed attempts. Next attempt in {}",
            fmt_wait((self.wait_until - t).div_ceil(1000))
        ))
    }

    /// The cooldown message when its seconds value changed since the last
    /// call, so the event loop refreshes at most once per second.
    pub fn cooldown_tick(&mut self, t: u64) -> Option<String> {
        if self.wait_until <= t {
            return None;
        }
        let secs = (self.wait_until - t).div_ceil(1000);
        if self.wait_shown == Some(secs) {
            return None;
        }
        self.wait_shown = Some(secs);
        Some(format!(
            "Too many failed attempts. Next attempt in {}",
            fmt_wait(secs)
        ))
    }
}

/// "42s", "9m32s", "59m59s".
fn fmt_wait(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m{:02}s", secs / 60, secs % 60),
        _ => format!("{}m", secs / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_wait_until_the_fifth_failure() {
        let mut ui = Ui::new();
        for i in 0..4 {
            let t = i * 1000;
            ui.record_failure(t);
            assert!(ui.wait_until <= t, "failure {}", i + 1);
        }
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let mut ui = Ui::new();
        for i in 0..4 {
            ui.record_failure(i);
        }
        let wants = [
            10_000, 20_000, 40_000, 80_000, 160_000, 320_000, 600_000, 600_000,
        ];
        for (i, want) in wants.into_iter().enumerate() {
            // an hour apart keeps the sliding window empty
            let t = 1000 + i as u64 * HOUR_MS;
            ui.record_failure(t);
            assert_eq!(ui.wait_until - t, want, "failure {}", i + 5);
        }
    }

    #[test]
    fn hard_cap_allows_three_failures_per_hour() {
        let mut ui = Ui::new();
        // twelve quick failures bring the backoff to its cap and fill the window
        for i in 0..12 {
            ui.record_failure(i * 1000);
        }
        // the twelfth failure waits for the first to leave the hour
        assert_eq!(ui.wait_until, HOUR_MS);
        // attempts then proceed with the ten-minute backoff...
        ui.record_failure(HOUR_MS);
        assert_eq!(ui.wait_until - HOUR_MS, 600_000);
        ui.record_failure(HOUR_MS + 600_000);
        assert_eq!(ui.wait_until - (HOUR_MS + 600_000), 600_000);
        // ...until three sit in the window again: the hour binds
        ui.record_failure(HOUR_MS + 1_200_000);
        assert_eq!(ui.wait_until, 2 * HOUR_MS);
    }

    #[test]
    fn cooldown_message_counts_down() {
        let mut ui = Ui::new();
        for _ in 0..5 {
            ui.record_failure(0);
        }
        let msg = ui.wait_message(0).unwrap();
        assert!(msg.ends_with("in 10s"), "{msg}");
        assert!(ui.wait_message(1_000).unwrap().ends_with("in 9s"));
        assert!(ui.wait_message(9_999).unwrap().ends_with("in 1s"));
        assert_eq!(ui.wait_message(10_000), None);
        assert_eq!(fmt_wait(60), "1m00s");
        assert_eq!(fmt_wait(9 * 60 + 32), "9m32s");
    }

    #[test]
    fn cooldown_tick_fires_once_per_second() {
        let mut ui = Ui::new();
        for _ in 0..5 {
            ui.record_failure(0);
        }
        assert!(ui.cooldown_tick(0).is_some());
        assert!(ui.cooldown_tick(100).is_none()); // same second
        assert!(ui.cooldown_tick(999).is_none());
        assert!(ui.cooldown_tick(1_000).is_some()); // next second
        assert_eq!(ui.cooldown_tick(HOUR_MS), None); // wait over
    }
}
