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
/// Failures before the `THROTTLE_AFTER`-th only get the usual `DENIED_MS`
/// feedback. From the `THROTTLE_AFTER`-th failure on, every failure pushes
/// the next attempt back by `THROTTLE_BASE_MS`, doubled per further failure,
/// up to `THROTTLE_MAX_MS` -- the ten minutes pam_faillock uses by default.
/// Once that cap is reached (`HARD_AFTER` failures), a rolling window takes
/// over: once `MAX_PER_HOUR` failures sit in the last hour, the next attempt
/// waits until enough of them leave the window to keep the rolling count at
/// `MAX_PER_HOUR`.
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
/// failure can switch to the window.
pub const HARD_AFTER: u32 = 12;
/// Failures allowed in any rolling hour once the cap is active.
pub const MAX_PER_HOUR: usize = 3;
pub const HOUR_MS: u64 = 3_600_000;
/// Prefix of every cooldown countdown message.
const COOLDOWN_PREFIX: &str = "Too many failed attempts.";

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
        // rolling hour. The current failure is already in `recent`, so
        // wait until enough older failures leave for the next attempt to
        // make at most MAX_PER_HOUR failures in the hour.
        let window = if self.failures >= HARD_AFTER && self.recent.len() >= MAX_PER_HOUR {
            let len = self.recent.len();
            let oldest_to_expire = len - MAX_PER_HOUR;
            self.recent[oldest_to_expire] + HOUR_MS - t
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
            "{COOLDOWN_PREFIX} Next attempt in {}",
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
            "{COOLDOWN_PREFIX} Next attempt in {}",
            fmt_wait(secs)
        ))
    }

    /// Drop a countdown message whose wait has run out, so the last
    /// "in 1s" does not linger until the message timeout. Returns true
    /// when the message was cleared, so the caller can repaint. Other
    /// messages are left alone.
    pub fn clear_expired_wait(&mut self, t: u64) -> bool {
        if self.wait_until == 0 || self.wait_until > t {
            return false;
        }
        if self
            .message
            .as_deref()
            .is_some_and(|m| m.starts_with(COOLDOWN_PREFIX))
        {
            self.message = None;
            self.wait_until = 0;
            self.wait_shown = None;
            true
        } else {
            false
        }
    }
}

/// "42s", "9m32s", "1h00m".
fn fmt_wait(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m{:02}s", secs / 60, secs % 60),
        _ => format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60),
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
        // Twelve quick failures bring the backoff to its cap and fill the window.
        for i in 0..12 {
            ui.record_failure(i * 1000);
        }
        // Ten of those failures must leave before another attempt: two
        // remaining plus the next failure make the allowed three.
        let first_wait = ui.wait_until;
        assert_eq!(first_wait, HOUR_MS + 9_000);
        assert!(ui.wait_message(11_000).unwrap().ends_with("in 59m58s"));

        // At the deadline only the two newest earlier failures remain.
        ui.record_failure(first_wait);
        assert_eq!(ui.recent.len(), MAX_PER_HOUR);
        assert_eq!(ui.wait_until - first_wait, THROTTLE_MAX_MS);

        // The next two attempts are spaced by the ten-minute backoff.
        let second = first_wait + THROTTLE_MAX_MS;
        ui.record_failure(second);
        assert_eq!(ui.recent.len(), 2);
        let third = second + THROTTLE_MAX_MS;
        ui.record_failure(third);
        assert_eq!(ui.recent.len(), MAX_PER_HOUR);
        // With three in the window, the oldest one's expiry binds.
        assert_eq!(ui.wait_until, first_wait + HOUR_MS);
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
        assert_eq!(fmt_wait(3600), "1h00m");
        assert_eq!(fmt_wait(3660), "1h01m");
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

    #[test]
    fn clear_expired_wait_drops_only_the_countdown() {
        let mut ui = Ui::new();
        for _ in 0..5 {
            ui.record_failure(0);
        }
        ui.message = Some(ui.wait_message(0).unwrap());
        assert!(!ui.clear_expired_wait(9_999)); // still waiting
        assert!(ui.message.is_some());
        assert!(ui.clear_expired_wait(10_000));
        assert_eq!(ui.message, None);
        assert_eq!(ui.wait_until, 0);
        // a non-countdown message survives an expired wait
        let mut ui = Ui::new();
        for _ in 0..5 {
            ui.record_failure(0);
        }
        ui.message = Some("Place your finger on the reader".into());
        assert!(!ui.clear_expired_wait(10_000));
        assert!(ui.message.is_some());
    }
}
