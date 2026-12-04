//! A deadline that each line showing progress restarts.

use super::{Moving, Pace, RAISED, deadline, past, strip_colour};

/// The `Moving` of a tool with a deadline in all: only a wait for a lock restarts it.
pub(super) fn never(_line: &str) -> bool {
    false
}

/// What restarts the deadline, the deadline, and how a run that passed it is told.
pub(super) fn pacing(pace: Option<Pace>) -> (Moving, std::time::Duration, &'static str) {
    match pace {
        Some((moving, idle)) => (moving, idle, "no progress for"),
        None => (never, deadline(), "still running after"),
    }
}

/// Whether cargo says that it waits for a lock another run holds. The deadline starts again when
/// that wait begins and when it ends, so two runs that wait for each other still end.
pub(super) fn waits(line: &str) -> bool {
    strip_colour(line)
        .trim_start()
        .starts_with("Blocking waiting for file lock")
}

/// A deadline that each line showing progress restarts.
pub(super) struct Paced {
    moved: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pub(super) seen: u64,
    since: std::time::Instant,
    limit: std::time::Duration,
    told: &'static str,
}

impl Paced {
    pub(super) fn new(
        moved: std::sync::Arc<std::sync::atomic::AtomicU64>,
        (limit, told): (std::time::Duration, &'static str),
    ) -> Self {
        Self {
            moved,
            seen: 0,
            since: std::time::Instant::now(),
            limit,
            told,
        }
    }

    /// Refuses once no line showing progress arrived within the limit.
    pub(super) fn check(&mut self) -> Result<(), String> {
        let now = self.moved.load(std::sync::atomic::Ordering::Relaxed);
        if now != self.seen {
            self.seen = now;
            self.since = std::time::Instant::now();
        }
        if past(self.since.elapsed(), self.limit) {
            Err(format!(
                "{} {}s{RAISED}; cleanup requested",
                self.told,
                self.limit.as_secs()
            ))
        } else {
            Ok(())
        }
    }
}
