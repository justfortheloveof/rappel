//! The Size budget shared between the UI thread and the clipboard owner.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rappel_core::SizeBudget;

/// A Size budget the UI thread stores and the clipboard owner reads per capture.
///
/// The cell holds one standalone number that is read once per capture and never
/// publishes any other data, so a relaxed load and store lose nothing: there is
/// no second value whose visibility could depend on it.
#[derive(Clone, Debug)]
pub(crate) struct SharedSizeBudget(Arc<AtomicU64>);

impl SharedSizeBudget {
    /// A cell holding `budget` until the UI thread stores another one.
    pub(crate) fn new(budget: SizeBudget) -> Self {
        Self(Arc::new(AtomicU64::new(budget.bytes())))
    }

    /// Stores the budget the next capture reads.
    pub(crate) fn set(&self, budget: SizeBudget) {
        self.0.store(budget.bytes(), Ordering::Relaxed);
    }

    /// The budget the next capture reads.
    pub(crate) fn load(&self) -> SizeBudget {
        SizeBudget::new(self.0.load(Ordering::Relaxed))
    }
}

impl Default for SharedSizeBudget {
    fn default() -> Self {
        Self::new(SizeBudget::default())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    #[test]
    fn the_budget_stored_before_a_read_is_the_value_the_owner_sees() {
        let shared = SharedSizeBudget::new(SizeBudget::new(2 * 1024 * 1024));

        assert_eq!(shared.load(), SizeBudget::new(2 * 1024 * 1024));
    }

    #[test]
    fn a_later_store_replaces_the_budget_the_owner_reads() {
        let shared = SharedSizeBudget::new(SizeBudget::new(2 * 1024 * 1024));
        let owner_cell = shared.clone();
        let (read_now, wait_to_read) = mpsc::channel();
        let owner = thread::spawn(move || {
            wait_to_read.recv().expect("the owner is told to read");
            owner_cell.load()
        });

        shared.set(SizeBudget::new(8 * 1024 * 1024));
        read_now.send(()).expect("the owner is told to read");

        let seen = owner.join().expect("the owner thread runs");
        assert_eq!(seen, SizeBudget::new(8 * 1024 * 1024));
    }

    #[test]
    fn the_default_is_the_shipped_default() {
        assert_eq!(
            SharedSizeBudget::default().load().bytes(),
            SizeBudget::DEFAULT_BYTES
        );
    }
}
