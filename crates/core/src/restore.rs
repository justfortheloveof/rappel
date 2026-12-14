//! Restore results shared across the clipboard adapter seam.

/// Whether a Restore reached the clipboard.
///
/// `Accepted` means at least one planned write reached the clipboard, so a
/// partial Restore and a close failure after a successful write are accepted.
/// `Rejected` means no planned write reached the clipboard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestoreOutcome {
    Accepted,
    Rejected,
}
