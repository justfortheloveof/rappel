//! The one copy of whether the window is shown.
//!
//! Pure and egui-free: it holds one `shown` flag (starting shown, as the
//! viewport does) and the transition table, and returns the steps
//! [`UiShell`](crate::UiShell) carries out. Every hide updates the flag at
//! once, so a keybind press right after a hide summons, and no duplicate
//! hide command is sent. Ordinary frame events reach [`Visibility::apply`]
//! only while picker logic runs, never while launch owns the window.

use crate::FrameEvents;

/// The one copy of the window's shown/hidden state, owned by
/// [`UiShell`](crate::UiShell). The launch lifecycle requests quiet hides
/// and landed-splash shows through [`Visibility::request_hide`] and
/// [`Visibility::request_show`] without owning a second shown flag.
pub(crate) struct Visibility {
    shown: bool,
}

/// One step of a frame, decided by the transition table and carried out by
/// [`UiShell`](crate::UiShell).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    /// Nothing to carry out.
    None,
    /// A show-and-focus request: show the window and focus it.
    Summon,
    /// A hide: hide the window.
    Hide,
    /// A keybind press while shown: treat it as Escape on the current screen.
    KeybindAsEscape,
}

impl Visibility {
    /// The viewport starts shown.
    pub(crate) fn new() -> Self {
        Self { shown: true }
    }

    /// True while the window is hidden from screen.
    pub(crate) fn is_hidden(&self) -> bool {
        !self.shown
    }

    /// Judges a frame's input against the state the frame started with, updates
    /// the state the steps leave it in, and returns the steps to carry out, in
    /// order.
    ///
    /// Called only inside picker logic, never while launch owns the window.
    pub(crate) fn apply(&mut self, events: FrameEvents) -> [Step; 2] {
        // Compositor corrections come first, before the judgement: the window
        // is already wherever the compositor says it is, so a correction
        // moves the flag without emitting a step — moving it would be wrong.
        // Exposure is applied first, then concealment, as a safe order if
        // both ever arrive in one frame.
        if events.window_exposed {
            self.shown = true;
        }
        if events.window_concealed {
            self.shown = false;
        }
        // Judged against the frame-start state: a hide input left over from a
        // summon frame cannot undo the summon, and a keybind pressed in the
        // frame right after a hide summons instead of closing. A click in the
        // frame supersedes a hide input, so a click never hides.
        let shown = self.shown;
        let clicked = events.tray_clicked;
        let keybind = events.keybind_pressed;
        // A pending workspace change is the same hide input as a focus loss,
        // with one difference: it is stale by the time the user acts. It
        // leaves a shown window sitting on an inactive workspace, and an
        // explicit intent wins over it — a keybind summons the window to the
        // active workspace instead of hiding, and a click re-summons as
        // usual. A focus loss is a genuine edge and keeps its documented
        // precedence over both.
        let stale_change = events.workspace_changed && !events.focus_lost;
        let superseded = clicked || (stale_change && keybind);
        let hide = shown && (events.focus_lost || stale_change) && !superseded;
        self.shown = (shown && !hide) || (!shown && keybind) || clicked;
        let show_or_keybind = if clicked || (stale_change && keybind && shown) {
            // A click, or a keybind that beat a stale workspace change,
            // summons: the window comes to the user.
            Step::Summon
        } else {
            step_if(
                keybind,
                if shown {
                    Step::KeybindAsEscape
                } else {
                    Step::Summon
                },
            )
        };
        [step_if(hide, Step::Hide), show_or_keybind]
    }

    /// Requests a hide from a Close action, a successful Selection, or the
    /// quiet hide at `begin_splash_launch`, which ignores the return and sends
    /// no viewport command.
    ///
    /// Returns true on the transition to hidden, so the caller sends the
    /// single `Visible(false)` command; a hide while hidden sends nothing.
    pub(crate) fn request_hide(&mut self) -> bool {
        let transitioned = self.shown;
        self.shown = false;
        transitioned
    }

    /// Requests a show for the landed-splash summon, paired explicitly with
    /// `VisibilityCommand::Summon` rather than produced by `apply`.
    ///
    /// Returns true on the transition to shown, mirroring `request_hide`.
    pub(crate) fn request_show(&mut self) -> bool {
        let transitioned = !self.shown;
        self.shown = true;
        transitioned
    }
}

/// The step an event that did not occur becomes.
fn step_if(occurred: bool, step: Step) -> Step {
    if occurred { step } else { Step::None }
}

#[cfg(test)]
mod tests {
    use super::{FrameEvents, Step, Visibility};

    fn events(keybind_pressed: bool, focus_lost: bool, tray_clicked: bool) -> FrameEvents {
        FrameEvents {
            keybind_pressed,
            focus_lost,
            tray_clicked,
            ..Default::default()
        }
    }

    /// A `Visibility` taken to hidden the way a hide leaves it.
    fn hidden() -> Visibility {
        let mut visibility = Visibility::new();
        assert!(visibility.request_hide());
        visibility
    }

    #[test]
    fn a_keybind_press_while_hidden_summons_and_shows() {
        let mut visibility = hidden();

        let steps = visibility.apply(events(true, false, false));

        assert_eq!(steps, [Step::None, Step::Summon]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn a_keybind_press_while_shown_becomes_escape() {
        let mut visibility = Visibility::new();

        let steps = visibility.apply(events(true, false, false));

        assert_eq!(steps, [Step::None, Step::KeybindAsEscape]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn a_focus_loss_while_shown_hides() {
        let mut visibility = Visibility::new();

        let steps = visibility.apply(events(false, true, false));

        assert_eq!(steps, [Step::Hide, Step::None]);
        assert!(visibility.is_hidden());
    }

    #[test]
    fn a_focus_loss_while_hidden_does_nothing() {
        let mut visibility = hidden();

        let steps = visibility.apply(events(false, true, false));

        assert_eq!(steps, [Step::None, Step::None]);
        assert!(visibility.is_hidden());
    }

    #[test]
    fn a_stale_focus_loss_is_discarded_on_a_summon_frame() {
        let mut visibility = hidden();

        let steps = visibility.apply(events(true, true, false));

        assert_eq!(steps, [Step::None, Step::Summon]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn a_focus_loss_and_a_keybind_in_one_frame_yield_hide_then_escape() {
        let mut visibility = Visibility::new();

        let steps = visibility.apply(events(true, true, false));

        assert_eq!(steps, [Step::Hide, Step::KeybindAsEscape]);
        assert!(visibility.is_hidden());
    }

    #[test]
    fn a_tray_click_while_hidden_summons_and_shows() {
        let mut visibility = hidden();

        let steps = visibility.apply(events(false, false, true));

        assert_eq!(steps, [Step::None, Step::Summon]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn a_tray_click_while_shown_re_summons_and_never_hides() {
        let mut visibility = Visibility::new();

        let steps = visibility.apply(events(false, false, true));

        assert_eq!(steps, [Step::None, Step::Summon]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn a_tray_click_and_a_keybind_in_one_frame_summon_rather_than_escape() {
        let mut visibility = Visibility::new();

        let steps = visibility.apply(events(true, false, true));

        assert_eq!(steps, [Step::None, Step::Summon]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn a_stale_focus_loss_is_discarded_on_a_click_frame() {
        let mut visibility = Visibility::new();

        let steps = visibility.apply(events(false, true, true));

        assert_eq!(steps, [Step::None, Step::Summon]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn a_genuine_focus_loss_in_a_later_frame_still_hides() {
        let mut visibility = Visibility::new();
        assert_eq!(
            visibility.apply(events(false, false, true)),
            [Step::None, Step::Summon]
        );

        let steps = visibility.apply(events(false, true, false));

        assert_eq!(steps, [Step::Hide, Step::None]);
        assert!(visibility.is_hidden());
    }

    #[test]
    fn a_hide_while_hidden_requests_nothing() {
        let mut visibility = hidden();

        assert!(!visibility.request_hide());
        assert!(visibility.is_hidden());
    }

    #[test]
    fn a_workspace_change_while_shown_hides() {
        let mut visibility = Visibility::new();

        let steps = visibility.apply(FrameEvents {
            workspace_changed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::Hide, Step::None]);
        assert!(visibility.is_hidden());
    }

    #[test]
    fn a_workspace_change_while_hidden_does_nothing() {
        let mut visibility = hidden();

        let steps = visibility.apply(FrameEvents {
            workspace_changed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::None, Step::None]);
        assert!(visibility.is_hidden());
    }

    #[test]
    fn a_focus_loss_and_a_workspace_change_in_one_frame_yield_one_hide() {
        let mut visibility = Visibility::new();

        let steps = visibility.apply(FrameEvents {
            focus_lost: true,
            workspace_changed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::Hide, Step::None]);
        assert!(visibility.is_hidden());
    }

    #[test]
    fn a_workspace_change_and_a_keybind_in_one_frame_summon_rather_than_hide() {
        // The window sits on an inactive workspace; the press means "show it
        // to me here", so the press wins over the pending hide.
        let mut visibility = Visibility::new();

        let steps = visibility.apply(FrameEvents {
            keybind_pressed: true,
            workspace_changed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::None, Step::Summon]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn a_stale_workspace_change_is_discarded_on_a_summon_frame() {
        let mut visibility = hidden();

        let steps = visibility.apply(FrameEvents {
            keybind_pressed: true,
            workspace_changed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::None, Step::Summon]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn a_stale_workspace_change_is_discarded_on_a_click_frame() {
        let mut visibility = Visibility::new();

        let steps = visibility.apply(FrameEvents {
            tray_clicked: true,
            workspace_changed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::None, Step::Summon]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn a_focus_loss_and_a_keybind_with_a_workspace_change_yield_hide_then_escape() {
        // A focus loss is a genuine edge and keeps its documented precedence
        // over a keybind, even with a workspace change pending.
        let mut visibility = Visibility::new();

        let steps = visibility.apply(FrameEvents {
            keybind_pressed: true,
            focus_lost: true,
            workspace_changed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::Hide, Step::KeybindAsEscape]);
        assert!(visibility.is_hidden());
    }

    #[test]
    fn an_exposure_while_hidden_corrects_shown_without_a_step() {
        let mut visibility = hidden();

        let steps = visibility.apply(FrameEvents {
            window_exposed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::None, Step::None]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn a_concealment_while_shown_corrects_hidden_without_a_step() {
        let mut visibility = Visibility::new();

        let steps = visibility.apply(FrameEvents {
            window_concealed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::None, Step::None]);
        assert!(visibility.is_hidden());
    }

    #[test]
    fn an_exposure_and_a_keybind_in_one_frame_hide_rather_than_summon() {
        // The exposure makes the window shown first, so the press reads as
        // the escape of a shown window — the step that hides — not as a
        // summon. As with any keybind while shown, the hide is carried out
        // by the step, leaving the judgement itself shown.
        let mut visibility = hidden();

        let steps = visibility.apply(FrameEvents {
            keybind_pressed: true,
            window_exposed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::None, Step::KeybindAsEscape]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn a_concealment_and_a_keybind_in_one_frame_summon() {
        // The concealment makes the window hidden first, so the press is a
        // summon of a hidden window.
        let mut visibility = Visibility::new();

        let steps = visibility.apply(FrameEvents {
            keybind_pressed: true,
            window_concealed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::None, Step::Summon]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn an_exposure_while_shown_is_a_no_op() {
        let mut visibility = Visibility::new();

        let steps = visibility.apply(FrameEvents {
            window_exposed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::None, Step::None]);
        assert!(!visibility.is_hidden());
    }

    #[test]
    fn a_concealment_while_hidden_is_a_no_op() {
        let mut visibility = hidden();

        let steps = visibility.apply(FrameEvents {
            window_concealed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::None, Step::None]);
        assert!(visibility.is_hidden());
    }

    #[test]
    fn an_exposure_with_a_pending_workspace_change_hides() {
        // The correction makes the shown window visible, then the pending
        // workspace change hides it as it hides any shown window.
        let mut visibility = hidden();

        let steps = visibility.apply(FrameEvents {
            workspace_changed: true,
            window_exposed: true,
            ..Default::default()
        });

        assert_eq!(steps, [Step::Hide, Step::None]);
        assert!(visibility.is_hidden());
    }

    #[test]
    fn a_hide_request_after_an_exposure_transitions_once() {
        let mut visibility = hidden();
        visibility.apply(FrameEvents {
            window_exposed: true,
            ..Default::default()
        });

        assert!(visibility.request_hide());
        assert!(visibility.is_hidden());
        assert!(!visibility.request_hide());
    }
}
