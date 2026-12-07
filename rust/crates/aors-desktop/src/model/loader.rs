use std::time::{Duration, Instant};

/// Turns bursts of change events into few requests: at most one load in
/// flight, at most one queued behind it, and at least `min_gap` between
/// starts. A streaming reply sends ~10 events a second; a view refreshes at
/// most that often, never piling up requests.
#[derive(Debug)]
pub struct Coalesced {
    min_gap: Duration,
    running: bool,
    queued: bool,
    last_start: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Poll {
    /// Nothing to do.
    Idle,
    /// Start the load now.
    Start,
    /// A load is due after this long; repaint then.
    Wait(Duration),
}

impl Coalesced {
    pub fn new(min_gap: Duration) -> Self {
        Self {
            min_gap,
            running: false,
            queued: false,
            last_start: None,
        }
    }

    /// Asks for a load (now, or after the one in flight).
    pub fn request(&mut self) {
        self.queued = true;
    }

    pub fn poll(&mut self, now: Instant) -> Poll {
        if self.running || !self.queued {
            return Poll::Idle;
        }
        if let Some(last) = self.last_start {
            let due = last + self.min_gap;
            if due > now {
                return Poll::Wait(due - now);
            }
        }
        self.running = true;
        self.queued = false;
        self.last_start = Some(now);
        Poll::Start
    }

    /// The load in flight answered.
    pub fn finished(&mut self) {
        self.running = false;
    }

    /// Forgets a load in flight (its answer will be dropped as stale).
    pub fn reset(&mut self) {
        self.running = false;
        self.queued = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_one_load_at_a_time_with_a_gap() {
        let gap = Duration::from_millis(250);
        let mut c = Coalesced::new(gap);
        let t0 = Instant::now();
        assert_eq!(c.poll(t0), Poll::Idle);
        c.request();
        assert_eq!(c.poll(t0), Poll::Start);
        // Requests while one runs collapse into one queued load.
        c.request();
        c.request();
        assert_eq!(c.poll(t0), Poll::Idle);
        c.finished();
        assert_eq!(
            c.poll(t0 + Duration::from_millis(100)),
            Poll::Wait(Duration::from_millis(150))
        );
        assert_eq!(c.poll(t0 + gap), Poll::Start);
        c.finished();
        assert_eq!(c.poll(t0 + gap * 4), Poll::Idle);
    }

    #[test]
    fn reset_drops_the_queue() {
        let mut c = Coalesced::new(Duration::ZERO);
        c.request();
        assert_eq!(c.poll(Instant::now()), Poll::Start);
        c.request();
        c.reset();
        assert_eq!(c.poll(Instant::now()), Poll::Idle);
    }
}
