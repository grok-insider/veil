//! What was asked for and has not come yet.

use veil_platform::programs::Stop;

/// An answer on its way. Asking again gives up the one before, and what was given up is neither
/// worked on any longer nor taken when it comes all the same.
#[derive(Default)]
pub struct Awaited(Option<Stop>);

impl Awaited {
    /// Wait for a new answer, which is told by what this returns.
    pub fn ask(&mut self) -> Stop {
        self.give_up();
        self.0.insert(Stop::default()).clone()
    }

    /// `false` when nothing was awaited.
    pub fn give_up(&mut self) -> bool {
        let asked = self.0.take();
        if let Some(stop) = &asked {
            stop.call_off();
        }
        asked.is_some()
    }

    /// The answer to `asked` is here. `false` when nobody wants it any more.
    pub fn answered(&mut self, asked: &Stop) -> bool {
        if asked.is_called_off() {
            return false;
        }
        self.0 = None;
        true
    }

    pub fn is_open(&self) -> bool {
        self.0.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_question_is_answered() {
        let mut awaited = Awaited::default();
        assert!(!awaited.is_open());
        assert!(!awaited.give_up());

        let first = awaited.ask();
        let second = awaited.ask();
        assert!(first.is_called_off());
        assert!(!awaited.answered(&first));
        assert!(awaited.is_open(), "the second is still to come");
        assert!(awaited.answered(&second));
        assert!(!awaited.is_open());

        let third = awaited.ask();
        assert!(awaited.give_up());
        assert!(!awaited.answered(&third));
    }
}
