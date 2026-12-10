//! The post-summon churn guard: the constant that bounds the window of
//! focus-loss edges deferred after an executed summon, and the pure judgement
//! that decides each frame's edge against the guard and the confirmation it
//! drives.

use std::time::{Duration, Instant};

/// How long the post-summon focus-churn guard runs on Linux: the window of
/// focus-loss edges deferred after an executed summon, until each is verified
/// against the compositor.
///
/// The summon's own move onto the active workspace churns focus for a few
/// milliseconds. A live capture measured the compositor's `movewindow` at
/// +0 ms, the window becoming active at +4 ms, and a spurious
/// `Focused(false)` edge arriving at +3 ms — the app judged shown plus
/// focus lost and hid its own fresh summon. The guard defers edges for
/// 500 ms, about 100 times the measured churn window, and each deferred edge
/// is verified by a background confirmation instead of being dropped blind:
/// the churn is still dropped, but a genuine away-click inside the window now
/// hides about 50 ms after the click instead of waiting for Escape or a
/// workspace switch.
pub(crate) const SUMMON_CHURN_GUARD: Duration = Duration::from_millis(500);

/// The deadline an executed summon arms the post-summon churn guard with.
pub(crate) fn summon_churn_guard_deadline(now: Instant) -> Option<Instant> {
    Some(now + SUMMON_CHURN_GUARD)
}

/// Whether the post-summon churn guard is active at `now`: armed by an
/// executed summon, active only strictly before its deadline, and expiring on
/// its own — the timestamps are compared, no timer is needed.
pub(crate) fn churn_guard_is_active(guard_until: Option<Instant>, now: Instant) -> bool {
    match guard_until {
        Some(until) => now < until,
        None => false,
    }
}

/// What this frame does with a focus-loss edge, judged against the churn
/// guard and the confirmation state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FocusEdgeAction {
    /// No action: the frame's focus-loss output stands on its own.
    None,
    /// The edge is deferred: start the background confirmation of it.
    ConfirmFocusLoss,
}

/// Judges this frame's focus-loss edge against the post-summon churn guard,
/// replacing the blind drop with a ground-truth verification:
///
/// - A verdict taken from a confirmation is a genuine loss: report the edge so
///   the hide proceeds, inside or after the guard.
/// - An edge inside the guard is deferred (reported false): its churn or
///   genuineness is unknown until the confirmation queries the compositor.
///   With no confirmation in flight the frame starts one; further edges
///   coalesce into the running query, which judges the window's current state.
/// - An edge outside the guard passes through unchanged — today's behavior.
pub(crate) fn judge_focus_edge(
    edge: bool,
    guard_active: bool,
    pending_in_flight: bool,
    confirmed: bool,
) -> (bool, FocusEdgeAction) {
    if confirmed {
        return (true, FocusEdgeAction::None);
    }
    if edge && guard_active {
        return (
            false,
            if pending_in_flight {
                FocusEdgeAction::None
            } else {
                FocusEdgeAction::ConfirmFocusLoss
            },
        );
    }
    (edge, FocusEdgeAction::None)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{
        FocusEdgeAction, SUMMON_CHURN_GUARD, churn_guard_is_active, judge_focus_edge,
        summon_churn_guard_deadline,
    };

    #[test]
    fn a_summon_arms_a_churn_guard_deadline() {
        let now = Instant::now();

        let deadline = summon_churn_guard_deadline(now);

        assert_eq!(deadline, Some(now + SUMMON_CHURN_GUARD));
    }

    #[test]
    fn the_churn_guard_is_active_only_strictly_before_its_deadline() {
        let now = Instant::now();

        // No guard armed, and a guard that has expired: both inactive.
        assert!(!churn_guard_is_active(None, now));
        assert!(!churn_guard_is_active(
            Some(now - Duration::from_millis(1)),
            now
        ));
        // Active strictly before the deadline: the deadline instant itself,
        // and anything after it, is outside the guard.
        assert!(churn_guard_is_active(
            Some(now + Duration::from_millis(1)),
            now
        ));
        assert!(!churn_guard_is_active(Some(now), now));
    }

    #[test]
    fn an_edge_inside_the_guard_without_a_confirmation_in_flight_defers_and_starts_one() {
        // The edge is not judged yet — its churn or genuineness is unknown
        // until the confirmation queries the compositor — so it is deferred
        // and the frame starts the confirmation.
        let (focus_lost, action) = judge_focus_edge(true, true, false, false);

        assert!(!focus_lost);
        assert_eq!(action, FocusEdgeAction::ConfirmFocusLoss);
    }

    #[test]
    fn an_edge_inside_the_guard_with_a_confirmation_in_flight_defers_without_starting_another() {
        // The deferred edges coalesce into the running query: starting a
        // second confirmation would only re-ask the same question.
        let (focus_lost, action) = judge_focus_edge(true, true, true, false);

        assert!(!focus_lost);
        assert_eq!(action, FocusEdgeAction::None);
    }

    #[test]
    fn a_confirmed_loss_is_reported_so_the_hide_proceeds() {
        // The verdict of a deferred edge outranks everything: it is reported
        // on the frame that takes it, with or without a fresh edge, inside
        // or after the guard — the hide runs through the unchanged state
        // machine.
        for (edge, guard_active) in [(true, true), (false, true), (true, false), (false, false)] {
            let (focus_lost, action) = judge_focus_edge(edge, guard_active, false, true);

            assert!(focus_lost, "edge={edge} guard_active={guard_active}");
            assert_eq!(action, FocusEdgeAction::None);
        }
    }

    #[test]
    fn an_edge_outside_the_guard_passes_through_unchanged() {
        // No guard armed, or the guard expired: today's behavior — the edge
        // reaches the state machine unverified.
        for (edge, guard_active) in [(true, false), (false, false)] {
            let (focus_lost, action) = judge_focus_edge(edge, guard_active, false, false);

            assert_eq!(focus_lost, edge, "guard_active={guard_active}");
            assert_eq!(action, FocusEdgeAction::None);
        }
    }

    #[test]
    fn a_quiet_frame_passes_through_unchanged_inside_and_outside_the_guard() {
        // A frame without an edge has nothing to verify or defer, inside the
        // guard or outside it.
        for guard_active in [true, false] {
            let (focus_lost, action) = judge_focus_edge(false, guard_active, false, false);

            assert!(!focus_lost, "guard_active={guard_active}");
            assert_eq!(action, FocusEdgeAction::None);
        }
    }
}
