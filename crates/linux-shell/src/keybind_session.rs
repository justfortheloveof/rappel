//! The pure keybind session: the protocol rules for registering, re-requesting,
//! and reporting a global keybind as ordered actions over abstract events.
//!
//! The session owns no Wayland types, threads, or clock reads; time enters
//! through events and leaves through deadlines.

use std::time::Instant;

use rappel_core::KeybindRegistration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Binding {
    pub keysym: u32,
    pub modifiers: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) struct RequestToken(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) struct BindingToken(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DenyReason {
    AlreadyBound,
    NotPermitted,
    Invalid,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RevokeReason {
    Removed,
    Superseded,
    NotPermitted,
    Unknown,
}

impl RevokeReason {
    /// Current policy: every reason the protocol defines re-requests the combo;
    /// an unrecognised/wire-unknown reason is treated conservatively and does not.
    pub(crate) fn is_known(self) -> bool {
        match self {
            Self::Removed | Self::Superseded | Self::NotPermitted => true,
            Self::Unknown => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Event {
    Request {
        token: RequestToken,
        binding: Binding,
        now: Instant,
    },
    ManagerAppeared,
    Bound {
        token: BindingToken,
    },
    Denied {
        token: BindingToken,
        reason: DenyReason,
    },
    Revoked {
        token: BindingToken,
        reason: RevokeReason,
    },
    Pressed {
        token: BindingToken,
    },
    Released {
        token: BindingToken,
    },
    ConnectionLost,
    Stop,
    Tick {
        now: Instant,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Bind {
        token: BindingToken,
        binding: Binding,
    },
    Destroy {
        token: BindingToken,
    },
    Complete {
        request: RequestToken,
        outcome: KeybindRegistration,
    },
    Press,
    Wake,
    Deadline(Option<Instant>),
}

pub(crate) struct KeybindSession {
    manager_available: bool,
    issued: Option<BindingToken>,
    requested: Option<Binding>,
    current_request: Option<RequestToken>,
    awaiting: Option<RequestToken>,
    bound: Option<Binding>,
    in_flight: bool,
    deferred: Option<(RequestToken, Binding)>,
    next_binding_token: u64,
    deadline: Option<Instant>,
}

impl KeybindSession {
    pub(crate) fn new() -> Self {
        Self {
            manager_available: false,
            issued: None,
            requested: None,
            current_request: None,
            awaiting: None,
            bound: None,
            in_flight: false,
            deferred: None,
            next_binding_token: 1,
            deadline: None,
        }
    }

    pub(crate) fn handle(&mut self, event: Event) -> Vec<Action> {
        match event {
            Event::Request {
                token,
                binding,
                now: _,
            } => self.on_request(token, binding),
            Event::ManagerAppeared => self.on_manager_appeared(),
            Event::Bound { token: _ } => self.on_bound(),
            Event::Denied {
                token: _,
                reason: _,
            } => self.on_denied(),
            Event::Revoked { token: _, reason } => self.on_revoked(reason),
            Event::Pressed { token: _ } => vec![Action::Press, Action::Wake],
            Event::Released { token: _ } => vec![],
            Event::ConnectionLost => self.on_connection_lost(),
            Event::Stop => vec![],
            Event::Tick { now: _ } => vec![Action::Deadline(self.deadline)],
        }
    }

    fn on_request(&mut self, request: RequestToken, binding: Binding) -> Vec<Action> {
        if self.manager_available {
            return self.apply_registration(request, binding);
        }
        let mut actions = Vec::new();
        if let Some((older, _)) = self.deferred.take() {
            actions.push(completed(older, KeybindRegistration::Failed));
        }
        self.deferred = Some((request, binding));
        actions
    }

    fn on_manager_appeared(&mut self) -> Vec<Action> {
        self.manager_available = true;
        let mut actions = Vec::new();
        if self.issued.is_none()
            && !self.in_flight
            && let Some(binding) = self.bound
        {
            actions.push(self.issue_bind(binding));
        }
        if let Some((request, binding)) = self.deferred.take() {
            actions.extend(self.apply_registration(request, binding));
        }
        actions
    }

    fn on_bound(&mut self) -> Vec<Action> {
        self.bound = self.requested;
        self.in_flight = false;
        let mut actions = Vec::new();
        if let Some(request) = self.awaiting.take() {
            actions.push(completed(request, KeybindRegistration::Registered));
        }
        actions
    }

    fn on_denied(&mut self) -> Vec<Action> {
        self.bound = None;
        self.in_flight = false;
        let mut actions = Vec::new();
        if let Some(action) = self.destroy_issued() {
            actions.push(action);
        }
        if let Some(request) = self.awaiting.take().or(self.current_request) {
            actions.push(completed(request, KeybindRegistration::Failed));
        }
        actions
    }

    fn on_revoked(&mut self, reason: RevokeReason) -> Vec<Action> {
        if !reason.is_known() {
            self.bound = None;
            return vec![];
        }
        if self.bound.is_none() {
            return vec![];
        }
        let mut actions = Vec::new();
        if let Some(action) = self.destroy_issued() {
            actions.push(action);
        }
        if let Some(binding) = self.requested {
            actions.push(self.issue_bind(binding));
        }
        actions
    }

    fn on_connection_lost(&mut self) -> Vec<Action> {
        self.manager_available = false;
        self.issued = None;
        self.in_flight = false;
        let mut actions = Vec::new();
        if let Some(request) = self.awaiting.take() {
            actions.push(completed(request, KeybindRegistration::Failed));
        }
        if let Some((request, _)) = self.deferred.take() {
            actions.push(completed(request, KeybindRegistration::Failed));
        }
        actions
    }

    fn apply_registration(&mut self, request: RequestToken, binding: Binding) -> Vec<Action> {
        let mut actions = Vec::new();
        if let Some(action) = self.destroy_issued() {
            actions.push(action);
        }
        self.bound = None;
        self.requested = Some(binding);
        self.current_request = Some(request);
        self.awaiting = Some(request);
        actions.push(self.issue_bind(binding));
        actions
    }

    fn issue_bind(&mut self, binding: Binding) -> Action {
        let token = self.allocate_binding_token();
        self.issued = Some(token);
        self.in_flight = true;
        Action::Bind { token, binding }
    }

    fn destroy_issued(&mut self) -> Option<Action> {
        self.issued.take().map(|token| Action::Destroy { token })
    }

    fn allocate_binding_token(&mut self) -> BindingToken {
        let token = BindingToken(self.next_binding_token);
        self.next_binding_token += 1;
        token
    }
}

fn completed(request: RequestToken, outcome: KeybindRegistration) -> Action {
    Action::Complete { request, outcome }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use rappel_core::KeybindRegistration;

    use super::{
        Action, Binding, BindingToken, DenyReason, Event, KeybindSession, RequestToken,
        RevokeReason,
    };

    const COMBO_A: Binding = Binding {
        keysym: 0x61,
        modifiers: 4,
    };
    const COMBO_B: Binding = Binding {
        keysym: 0x62,
        modifiers: 4,
    };

    fn request(token: u64, binding: Binding, now: Instant) -> Event {
        Event::Request {
            token: RequestToken(token),
            binding,
            now,
        }
    }

    fn binds(actions: &[Action]) -> Vec<(BindingToken, Binding)> {
        actions
            .iter()
            .filter_map(|action| match *action {
                Action::Bind { token, binding } => Some((token, binding)),
                _ => None,
            })
            .collect()
    }

    fn only_bind(actions: &[Action]) -> (BindingToken, Binding) {
        let mut found = binds(actions);
        assert_eq!(found.len(), 1, "expected one bind in {actions:?}");
        found.remove(0)
    }

    #[test]
    fn a_request_before_the_manager_is_deferred_until_it_appears_before_or_after_a_tick() {
        for tick_first in [false, true] {
            let now = Instant::now();
            let mut session = KeybindSession::new();

            assert_eq!(session.handle(request(1, COMBO_A, now)), vec![]);

            if tick_first {
                assert_eq!(
                    session.handle(Event::Tick {
                        now: now + Duration::from_secs(1),
                    }),
                    vec![Action::Deadline(None)]
                );
            }

            let actions = session.handle(Event::ManagerAppeared);
            let (token, binding) = only_bind(&actions);
            assert_eq!(binding, COMBO_A);
            assert_eq!(actions.len(), 1);

            let actions = session.handle(Event::Bound { token });
            assert_eq!(
                actions,
                vec![Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Registered,
                }]
            );
        }
    }

    #[test]
    fn a_request_binds_immediately_when_the_manager_is_present() {
        let now = Instant::now();
        let mut session = KeybindSession::new();
        assert_eq!(session.handle(Event::ManagerAppeared), vec![]);

        let actions = session.handle(request(7, COMBO_B, now));

        let (token, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_B);
        assert_eq!(actions.len(), 1);

        assert_eq!(
            session.handle(Event::Bound { token }),
            vec![Action::Complete {
                request: RequestToken(7),
                outcome: KeybindRegistration::Registered,
            }]
        );
    }

    #[test]
    fn a_tick_reports_no_deadline_without_changing_the_session() {
        let now = Instant::now();
        let mut session = KeybindSession::new();

        assert_eq!(
            session.handle(Event::Tick {
                now: now + Duration::from_secs(1),
            }),
            vec![Action::Deadline(None)]
        );

        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(3, COMBO_A, now));
        let (token, _) = only_bind(&actions);

        assert_eq!(
            session.handle(Event::Tick {
                now: now + Duration::from_secs(2),
            }),
            vec![Action::Deadline(None)]
        );
        assert_eq!(
            session.handle(Event::Bound { token }),
            vec![Action::Complete {
                request: RequestToken(3),
                outcome: KeybindRegistration::Registered,
            }]
        );
    }

    #[test]
    fn a_denied_request_destroys_the_issued_hotkey_then_fails_the_pending_request() {
        for reason in [
            DenyReason::AlreadyBound,
            DenyReason::NotPermitted,
            DenyReason::Invalid,
            DenyReason::Unknown,
        ] {
            let mut session = KeybindSession::new();
            session.handle(Event::ManagerAppeared);
            let actions = session.handle(request(5, COMBO_A, Instant::now()));
            let (token, _) = only_bind(&actions);

            assert_eq!(
                session.handle(Event::Denied { token, reason }),
                vec![
                    Action::Destroy { token },
                    Action::Complete {
                        request: RequestToken(5),
                        outcome: KeybindRegistration::Failed,
                    },
                ],
                "reason={reason:?}"
            );
        }
    }

    #[test]
    fn a_denial_clears_the_bound_combo_so_reconnect_does_not_rebind() {
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, Instant::now()));
        let (token, _) = only_bind(&actions);
        assert_eq!(
            session.handle(Event::Denied {
                token,
                reason: DenyReason::AlreadyBound,
            }),
            vec![
                Action::Destroy { token },
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Failed,
                },
            ]
        );

        assert_eq!(session.handle(Event::ConnectionLost), vec![]);
        assert_eq!(session.handle(Event::ManagerAppeared), vec![]);
    }

    #[test]
    fn a_known_revocation_rebinds_the_same_combo_with_a_new_token_and_answers_silently() {
        for reason in [
            RevokeReason::Removed,
            RevokeReason::Superseded,
            RevokeReason::NotPermitted,
        ] {
            let mut session = KeybindSession::new();
            session.handle(Event::ManagerAppeared);
            let actions = session.handle(request(1, COMBO_A, Instant::now()));
            let (original, _) = only_bind(&actions);
            assert_eq!(
                session.handle(Event::Bound { token: original }),
                vec![Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Registered,
                }]
            );

            let actions = session.handle(Event::Revoked {
                token: original,
                reason,
            });
            assert_eq!(actions.len(), 2, "reason={reason:?}");
            assert_eq!(actions[0], Action::Destroy { token: original });
            let Action::Bind { token, binding } = actions[1] else {
                panic!("expected a bind after destroy: {actions:?}");
            };
            assert_eq!(binding, COMBO_A, "reason={reason:?}");
            assert_ne!(token, original, "reason={reason:?}");

            assert_eq!(
                session.handle(Event::Bound { token }),
                vec![],
                "a successful re-request must stay silent, reason={reason:?}"
            );
        }
    }

    #[test]
    fn a_denied_re_request_without_an_awaiting_request_still_completes_the_current_request_as_failed()
     {
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, Instant::now()));
        let (original, _) = only_bind(&actions);
        session.handle(Event::Bound { token: original });

        let actions = session.handle(Event::Revoked {
            token: original,
            reason: RevokeReason::Removed,
        });
        let (rebound, binding) = only_bind(&actions[1..]);
        assert_eq!(binding, COMBO_A);

        assert_eq!(
            session.handle(Event::Denied {
                token: rebound,
                reason: DenyReason::NotPermitted,
            }),
            vec![
                Action::Destroy { token: rebound },
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Failed,
                },
            ]
        );
    }

    #[test]
    fn an_unknown_revocation_clears_the_bound_combo_without_actions_so_reconnect_does_not_bind() {
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, Instant::now()));
        let (token, _) = only_bind(&actions);
        session.handle(Event::Bound { token });

        assert_eq!(
            session.handle(Event::Revoked {
                token,
                reason: RevokeReason::Unknown,
            }),
            vec![]
        );
        assert_eq!(session.handle(Event::ConnectionLost), vec![]);
        assert_eq!(session.handle(Event::ManagerAppeared), vec![]);
    }

    #[test]
    fn a_new_request_destroys_the_issued_hotkey_before_binding_and_clears_the_bound_combo() {
        let now = Instant::now();
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, now));
        let (first, _) = only_bind(&actions);
        session.handle(Event::Bound { token: first });

        let actions = session.handle(request(2, COMBO_B, now));

        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0], Action::Destroy { token: first });
        let (second, binding) = only_bind(&actions[1..]);
        assert_eq!(binding, COMBO_B);
        assert_ne!(second, first);

        assert_eq!(
            session.handle(Event::ConnectionLost),
            vec![Action::Complete {
                request: RequestToken(2),
                outcome: KeybindRegistration::Failed,
            }]
        );
        assert_eq!(session.handle(Event::ManagerAppeared), vec![]);
    }

    #[test]
    fn connection_loss_fails_a_deferred_request_but_retains_the_bound_combo_for_reconnect() {
        let now = Instant::now();
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, now));
        let (original, _) = only_bind(&actions);
        session.handle(Event::Bound { token: original });

        assert_eq!(session.handle(Event::ConnectionLost), vec![]);
        assert_eq!(session.handle(request(9, COMBO_B, now)), vec![]);
        assert_eq!(
            session.handle(Event::ConnectionLost),
            vec![Action::Complete {
                request: RequestToken(9),
                outcome: KeybindRegistration::Failed,
            }]
        );

        let actions = session.handle(Event::ManagerAppeared);
        let (rebound, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_A);
        assert_ne!(rebound, original);
        assert_eq!(actions.len(), 1);
    }

    #[test]
    fn reconnect_rebinds_the_bound_combo_with_a_new_token_without_a_destroy_request() {
        let now = Instant::now();
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, now));
        let (original, _) = only_bind(&actions);
        session.handle(Event::Bound { token: original });

        assert_eq!(session.handle(Event::ConnectionLost), vec![]);

        let actions = session.handle(Event::ManagerAppeared);
        assert_eq!(actions.len(), 1);
        let (rebound, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_A);
        assert_ne!(rebound, original);
    }

    #[test]
    fn a_newer_deferred_request_fails_the_older_deferred_one() {
        let now = Instant::now();
        let mut session = KeybindSession::new();

        assert_eq!(session.handle(request(1, COMBO_A, now)), vec![]);
        assert_eq!(
            session.handle(request(2, COMBO_B, now)),
            vec![Action::Complete {
                request: RequestToken(1),
                outcome: KeybindRegistration::Failed,
            }]
        );

        let actions = session.handle(Event::ManagerAppeared);
        let (token, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_B);
        assert_eq!(
            session.handle(Event::Bound { token }),
            vec![Action::Complete {
                request: RequestToken(2),
                outcome: KeybindRegistration::Registered,
            }]
        );
    }

    #[test]
    fn a_manager_appearance_rebinds_then_applies_a_deferred_request_by_destroying_the_rebound_token()
     {
        let now = Instant::now();
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, now));
        let (original, _) = only_bind(&actions);
        session.handle(Event::Bound { token: original });
        session.handle(Event::ConnectionLost);
        assert_eq!(session.handle(request(2, COMBO_B, now)), vec![]);

        let actions = session.handle(Event::ManagerAppeared);
        assert_eq!(actions.len(), 3, "actions={actions:?}");
        let Action::Bind {
            token: reconnect_token,
            binding: reconnect_binding,
        } = actions[0]
        else {
            panic!("expected a reconnect bind: {actions:?}");
        };
        assert_eq!(reconnect_binding, COMBO_A);
        assert_eq!(
            actions[1],
            Action::Destroy {
                token: reconnect_token
            }
        );
        let Action::Bind { token, binding } = actions[2] else {
            panic!("expected a deferred bind: {actions:?}");
        };
        assert_eq!(binding, COMBO_B);
        assert_ne!(token, reconnect_token);
        assert_ne!(token, original);
        assert_eq!(
            session.handle(Event::Bound { token }),
            vec![Action::Complete {
                request: RequestToken(2),
                outcome: KeybindRegistration::Registered,
            }]
        );
    }

    #[test]
    fn a_press_emits_press_then_wake_and_a_release_emits_nothing() {
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, Instant::now()));
        let (token, _) = only_bind(&actions);
        session.handle(Event::Bound { token });

        assert_eq!(
            session.handle(Event::Pressed { token }),
            vec![Action::Press, Action::Wake]
        );
        assert_eq!(session.handle(Event::Released { token }), vec![]);
    }

    #[test]
    fn a_stop_event_emits_no_actions_and_leaves_the_session_unchanged() {
        let now = Instant::now();
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, now));
        let (token, _) = only_bind(&actions);

        assert_eq!(session.handle(Event::Stop), vec![]);
        assert_eq!(
            session.handle(Event::Bound { token }),
            vec![Action::Complete {
                request: RequestToken(1),
                outcome: KeybindRegistration::Registered,
            }]
        );
    }

    #[test]
    fn every_bind_gets_a_distinct_token_across_requests_revocations_and_reconnects() {
        let now = Instant::now();
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);

        let actions = session.handle(request(1, COMBO_A, now));
        let (first, _) = only_bind(&actions);
        session.handle(Event::Bound { token: first });

        let actions = session.handle(request(2, COMBO_B, now));
        let (second, _) = only_bind(&actions[1..]);
        session.handle(Event::Bound { token: second });

        let actions = session.handle(Event::Revoked {
            token: second,
            reason: RevokeReason::Removed,
        });
        let (third, _) = only_bind(&actions[1..]);
        session.handle(Event::Bound { token: third });

        session.handle(Event::ConnectionLost);
        let actions = session.handle(Event::ManagerAppeared);
        let (fourth, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_B);

        let tokens = [first, second, third, fourth];
        for (index, token) in tokens.iter().enumerate() {
            for other in &tokens[index + 1..] {
                assert_ne!(token, other, "tokens={tokens:?}");
            }
        }
    }
}
