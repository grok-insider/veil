//! Counting who holds something, for others to wait until nobody does.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use super::lock;

#[derive(Default)]
pub struct Holders {
    count: Mutex<usize>,
    none_left: Condvar,
}

/// One of the holders, until it is dropped.
pub struct Held(Arc<Holders>);

impl Holders {
    pub fn any(&self) -> bool {
        *lock(&self.count) > 0
    }

    pub fn hold(self: &Arc<Self>) -> Held {
        *lock(&self.count) += 1;
        Held(Arc::clone(self))
    }

    /// Hold it with nobody else. `None` when somebody already does.
    pub fn hold_alone(self: &Arc<Self>) -> Option<Held> {
        let mut count = lock(&self.count);
        if *count > 0 {
            return None;
        }
        *count = 1;
        Some(Held(Arc::clone(self)))
    }

    /// Wait until nobody holds it. `false` when that takes longer than `limit`.
    pub fn wait_until_none(&self, limit: Duration) -> bool {
        let count = lock(&self.count);
        let waited = self
            .none_left
            .wait_timeout_while(count, limit, |count| *count > 0);
        *waited.unwrap_or_else(PoisonError::into_inner).0 == 0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        *lock(&self.0.count) -= 1;
        self.0.none_left.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    const LONG: Duration = Duration::from_secs(10);

    #[test]
    fn whoever_waits_goes_on_after_the_last_holder() {
        let holders = Arc::new(Holders::default());
        assert!(holders.wait_until_none(Duration::ZERO));
        let (one, other) = (holders.hold(), holders.hold());
        assert!(!holders.wait_until_none(Duration::from_millis(1)));
        drop(one);
        assert!(holders.any());
        let last = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            drop(other);
        });
        assert!(holders.wait_until_none(LONG));
        assert!(!holders.any());
        last.join().unwrap();
    }

    #[test]
    fn only_one_can_hold_it_alone() {
        let holders = Arc::new(Holders::default());
        let alone = holders.hold_alone();
        assert!(alone.is_some() && holders.hold_alone().is_none());
        drop(alone);
        assert!(holders.hold_alone().is_some());
    }
}
