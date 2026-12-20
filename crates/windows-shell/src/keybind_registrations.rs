//! FIFO queue of synchronous keybind registration outcomes awaiting drain.

use std::collections::VecDeque;

use rappel_core::KeybindRegistration;

/// Keybind registration outcomes queued by the adapter or shell for the
/// registration drain.
#[derive(Default)]
pub(crate) struct KeybindRegistrationQueue {
    outcomes: VecDeque<KeybindRegistration>,
}

impl KeybindRegistrationQueue {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Appends one registration outcome to the drain.
    pub(crate) fn push(&mut self, outcome: KeybindRegistration) {
        self.outcomes.push_back(outcome);
    }

    /// Takes the oldest queued outcome, if any.
    pub(crate) fn try_take(&mut self) -> Option<KeybindRegistration> {
        self.outcomes.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use rappel_core::KeybindRegistration;

    use super::KeybindRegistrationQueue;

    #[test]
    fn a_new_queue_has_no_outcomes_to_drain() {
        assert_eq!(KeybindRegistrationQueue::new().try_take(), None);
    }

    #[test]
    fn draining_preserves_the_order_outcomes_were_queued() {
        let mut queue = KeybindRegistrationQueue::new();
        queue.push(KeybindRegistration::Failed);
        queue.push(KeybindRegistration::Registered);
        queue.push(KeybindRegistration::Failed);

        assert_eq!(queue.try_take(), Some(KeybindRegistration::Failed));
        assert_eq!(queue.try_take(), Some(KeybindRegistration::Registered));
        assert_eq!(queue.try_take(), Some(KeybindRegistration::Failed));
        assert_eq!(queue.try_take(), None);
    }
}
