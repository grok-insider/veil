//! How something ended that goes on for a while, for the commands that wait for it.

use std::sync::{Arc, Condvar, Mutex, PoisonError};

use veil_ipc::Response;

use super::lock;

/// How it ended, once it has.
#[derive(Default)]
pub struct Outcome {
    known: Mutex<Option<Response>>,
    came: Condvar,
}

impl Outcome {
    /// Of something that is over already.
    pub fn of(response: Response) -> Arc<Self> {
        Arc::new(Self {
            known: Mutex::new(Some(response)),
            ..Self::default()
        })
    }

    /// Wait until it is over.
    pub fn wait(&self) -> Response {
        let known = self
            .came
            .wait_while(lock(&self.known), |known| known.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        known.clone().unwrap_or(Response::Cancelled)
    }
}

/// Kept by whoever does it, to tell how it ended. When this goes without a word nothing came of it.
#[derive(Default)]
pub struct Teller(Arc<Outcome>);

impl Teller {
    pub fn outcome(&self) -> Arc<Outcome> {
        Arc::clone(&self.0)
    }

    /// Only the first word counts.
    pub fn tell(&self, response: Response) {
        lock(&self.0.known).get_or_insert(response);
        self.0.came.notify_all();
    }
}

impl Drop for Teller {
    fn drop(&mut self) {
        self.tell(Response::Cancelled);
    }
}

/// What to answer about something that has `begun`, or was called off before it did. Whoever
/// `waits` is told how it ended.
pub fn answer(begun: Option<Arc<Outcome>>, waits: bool) -> Response {
    match begun {
        Some(outcome) if waits => outcome.wait(),
        Some(_) => Response::Accepted,
        None => Response::Cancelled,
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Duration;

    use super::*;

    #[test]
    fn everybody_who_waits_gets_the_first_word() {
        let teller = Teller::default();
        let waiting = [teller.outcome(), teller.outcome()]
            .map(|outcome| thread::spawn(move || answer(Some(outcome), true)));
        assert_eq!(answer(Some(teller.outcome()), false), Response::Accepted);
        thread::sleep(Duration::from_millis(10));
        let saved = Response::Saved {
            path: "/shots/a.gif".into(),
        };
        teller.tell(saved.clone());
        teller.tell(Response::Cancelled);
        for waiting in waiting {
            assert_eq!(waiting.join().unwrap(), saved);
        }
        assert_eq!(teller.outcome().wait(), saved);
    }

    #[test]
    fn nobody_waits_for_what_nobody_does_any_more() {
        let teller = Teller::default();
        let outcome = teller.outcome();
        drop(teller);
        assert_eq!(outcome.wait(), Response::Cancelled);
        assert_eq!(answer(None, true), Response::Cancelled);
        assert_eq!(Outcome::of(Response::Accepted).wait(), Response::Accepted);
    }
}
