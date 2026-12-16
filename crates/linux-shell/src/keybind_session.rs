//! The pure keybind session: the protocol rules for registering, re-requesting,
//! and reporting a global keybind as ordered actions over abstract events.
//!
//! The session owns no Wayland types, threads, or clock reads; time enters
//! through events and leaves through deadlines.

use std::time::{Duration, Instant};

use rappel_core::KeybindRegistration;

pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(1);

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
    /// Only a superseded binding may be re-requested once. Every other reason,
    /// including unrecognised wire values normalised to [`Self::Unknown`], is
    /// final and must not rebind automatically.
    pub(crate) fn should_re_request(self) -> bool {
        matches!(self, Self::Superseded)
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
        now: Instant,
    },
    Pressed {
        token: BindingToken,
    },
    Released {
        token: BindingToken,
    },
    ConnectionLost,
    Connected,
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
    WakeWithRetries,
    LogRevocation,
    Deadline(Option<Instant>),
}

pub(crate) struct KeybindSession {
    manager_available: bool,
    disconnected: bool,
    issued: Option<BindingToken>,
    requested: Option<Binding>,
    current_request: Option<RequestToken>,
    awaiting: Option<RequestToken>,
    bound: Option<Binding>,
    /// Last successfully bound combo, retained across pending requests for reconnect.
    last_bound: Option<Binding>,
    in_flight: bool,
    deferred: Option<(RequestToken, Binding)>,
    next_binding_token: u64,
    deadline: Option<Instant>,
}

impl KeybindSession {
    pub(crate) fn new() -> Self {
        Self {
            manager_available: false,
            disconnected: false,
            issued: None,
            requested: None,
            current_request: None,
            awaiting: None,
            bound: None,
            last_bound: None,
            in_flight: false,
            deferred: None,
            next_binding_token: 1,
            deadline: None,
        }
    }

    pub(crate) fn is_current_binding_token(&self, token: BindingToken) -> bool {
        self.issued == Some(token)
    }

    pub(crate) fn handle(&mut self, event: Event) -> Vec<Action> {
        match event {
            Event::Request {
                token,
                binding,
                now,
            } => self.on_request(token, binding, now),
            Event::ManagerAppeared => self.on_manager_appeared(),
            Event::Bound { token } if self.is_current_binding_token(token) => self.on_bound(),
            Event::Denied { token, .. } if self.is_current_binding_token(token) => self.on_denied(),
            Event::Revoked { token, reason, now } if self.is_current_binding_token(token) => {
                self.on_revoked(reason, now)
            }
            Event::Pressed { token } if self.is_current_binding_token(token) => {
                vec![Action::Press, Action::Wake]
            }
            Event::Released { token } if self.is_current_binding_token(token) => vec![],
            Event::Bound { .. }
            | Event::Denied { .. }
            | Event::Revoked { .. }
            | Event::Pressed { .. }
            | Event::Released { .. } => vec![],
            Event::ConnectionLost => self.on_connection_lost(),
            Event::Connected => self.on_connected(),
            Event::Stop => vec![],
            Event::Tick { now } => self.on_tick(now),
        }
    }

    fn on_request(&mut self, request: RequestToken, binding: Binding, now: Instant) -> Vec<Action> {
        if self.disconnected {
            let mut actions = Vec::new();
            complete_with_wake(&mut actions, request, KeybindRegistration::Failed);
            return actions;
        }
        if self.manager_available {
            let deadline = now + REQUEST_TIMEOUT;
            self.deadline = Some(deadline);
            let mut actions = self.apply_registration(request, binding);
            actions.push(Action::Deadline(Some(deadline)));
            return actions;
        }
        let mut actions = Vec::new();
        if let Some(action) = self.destroy_issued() {
            actions.push(action);
        }
        self.bound = None;
        self.requested = None;
        self.current_request = None;
        self.awaiting = None;
        self.in_flight = false;
        self.deferred = Some((request, binding));
        let deadline = now + REQUEST_TIMEOUT;
        self.deadline = Some(deadline);
        actions.push(Action::Deadline(Some(deadline)));
        actions
    }

    fn on_tick(&mut self, now: Instant) -> Vec<Action> {
        let Some(deadline) = self.deadline else {
            return vec![Action::Deadline(None)];
        };
        if now < deadline {
            return vec![Action::Deadline(Some(deadline))];
        }
        let mut actions = Vec::new();
        if let Some(action) = self.destroy_issued() {
            actions.push(action);
        }
        self.in_flight = false;
        self.requested = None;
        self.bound = None;
        self.last_bound = None;
        self.deadline = None;
        let awaiting = self.awaiting.take();
        let current_request = self.current_request.take();
        let deferred = self.deferred.take().map(|(request, _)| request);
        if let Some(request) = awaiting.or(current_request).or(deferred) {
            complete_with_wake(&mut actions, request, KeybindRegistration::Failed);
        }
        actions.push(Action::Deadline(None));
        actions
    }

    fn on_connected(&mut self) -> Vec<Action> {
        self.disconnected = false;
        vec![]
    }

    fn on_manager_appeared(&mut self) -> Vec<Action> {
        self.disconnected = false;
        self.manager_available = true;
        let mut actions = Vec::new();
        if let Some((request, binding)) = self.deferred.take() {
            actions.extend(self.apply_registration(request, binding));
        } else if self.issued.is_none()
            && !self.in_flight
            && let Some(binding) = self.last_bound
        {
            actions.push(self.issue_bind(binding));
        }
        actions
    }

    fn on_bound(&mut self) -> Vec<Action> {
        self.bound = self.requested;
        self.last_bound = self.requested;
        self.in_flight = false;
        let mut actions = Vec::new();
        if let Some(request) = self.awaiting.take() {
            complete_with_wake(&mut actions, request, KeybindRegistration::Registered);
        }
        if let Some(action) = self.clear_deadline() {
            actions.push(action);
        }
        actions
    }

    fn on_denied(&mut self) -> Vec<Action> {
        let mut actions = Vec::new();
        self.tear_down_current_binding(&mut actions);
        actions
    }

    fn on_revoked(&mut self, reason: RevokeReason, now: Instant) -> Vec<Action> {
        if reason.should_re_request() {
            let Some(binding) = self.bound else {
                return vec![];
            };
            return self.re_request_superseded(binding, now);
        }
        let mut actions = vec![Action::LogRevocation];
        self.tear_down_current_binding(&mut actions);
        actions
    }

    fn re_request_superseded(&mut self, binding: Binding, now: Instant) -> Vec<Action> {
        let mut actions = Vec::new();
        if let Some(action) = self.destroy_issued() {
            actions.push(action);
        }
        self.bound = None;
        let deadline = now + REQUEST_TIMEOUT;
        self.deadline = Some(deadline);
        actions.push(self.issue_bind(binding));
        actions.push(Action::Deadline(Some(deadline)));
        actions
    }

    fn tear_down_current_binding(&mut self, actions: &mut Vec<Action>) {
        if let Some(action) = self.destroy_issued() {
            actions.push(action);
        }
        self.bound = None;
        self.last_bound = None;
        self.requested = None;
        self.in_flight = false;
        self.deferred = None;
        let awaiting = self.awaiting.take();
        let current_request = self.current_request.take();
        if let Some(request) = awaiting.or(current_request) {
            complete_with_wake(actions, request, KeybindRegistration::Failed);
        }
        if let Some(action) = self.clear_deadline() {
            actions.push(action);
        }
    }

    fn on_connection_lost(&mut self) -> Vec<Action> {
        let was_in_flight = self.in_flight;
        // A superseded re-request has no awaiting request and carries a deadline.
        let retry_pending = self.deadline.is_some();
        self.disconnected = true;
        self.manager_available = false;
        self.issued = None;
        self.in_flight = false;
        self.bound = None;
        let mut actions = Vec::new();
        if let Some(request) = self.awaiting.take() {
            complete_with_wake(&mut actions, request, KeybindRegistration::Failed);
        } else if was_in_flight
            && retry_pending
            && let Some(request) = self.current_request
        {
            complete_with_wake(&mut actions, request, KeybindRegistration::Failed);
        } else if let Some((request, _)) = self.deferred.take() {
            complete_with_wake(&mut actions, request, KeybindRegistration::Failed);
        }
        if let Some(action) = self.clear_deadline() {
            actions.push(action);
        }
        actions
    }

    fn apply_registration(&mut self, request: RequestToken, binding: Binding) -> Vec<Action> {
        let mut actions = Vec::new();
        if let Some(action) = self.destroy_issued() {
            actions.push(action);
        }
        self.deferred = None;
        self.bound = None;
        self.current_request = Some(request);
        self.awaiting = Some(request);
        actions.push(self.issue_bind(binding));
        actions
    }

    fn issue_bind(&mut self, binding: Binding) -> Action {
        let token = self.allocate_binding_token();
        self.requested = Some(binding);
        self.issued = Some(token);
        self.in_flight = true;
        Action::Bind { token, binding }
    }

    fn destroy_issued(&mut self) -> Option<Action> {
        self.issued.take().map(|token| Action::Destroy { token })
    }

    fn clear_deadline(&mut self) -> Option<Action> {
        self.deadline.take().map(|_| Action::Deadline(None))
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

fn complete_with_wake(
    actions: &mut Vec<Action>,
    request: RequestToken,
    outcome: KeybindRegistration,
) {
    actions.push(completed(request, outcome));
    actions.push(Action::WakeWithRetries);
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

    fn revoked(token: BindingToken, reason: RevokeReason, now: Instant) -> Event {
        Event::Revoked { token, reason, now }
    }

    fn bound_session(binding: Binding, now: Instant) -> (KeybindSession, BindingToken) {
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, binding, now));
        let (token, _) = only_bind(&actions);
        assert_eq!(
            session.handle(Event::Bound { token }),
            vec![
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Registered,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        (session, token)
    }

    fn bound_then_pending(now: Instant) -> (KeybindSession, BindingToken) {
        let (mut session, original) = bound_session(COMBO_A, now);
        let actions = session.handle(request(2, COMBO_B, now));
        assert_eq!(actions[0], Action::Destroy { token: original });
        let (pending, _) = only_bind(&actions[1..]);
        (session, pending)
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
    fn only_superseded_revocation_re_requests() {
        assert!(RevokeReason::Superseded.should_re_request());
        assert!(!RevokeReason::Removed.should_re_request());
        assert!(!RevokeReason::NotPermitted.should_re_request());
        assert!(!RevokeReason::Unknown.should_re_request());
    }

    #[test]
    fn a_request_before_the_manager_is_deferred_until_it_appears() {
        for tick_first in [false, true] {
            let now = Instant::now();
            let deadline = now + Duration::from_secs(1);
            let mut session = KeybindSession::new();

            assert_eq!(
                session.handle(request(1, COMBO_A, now)),
                vec![Action::Deadline(Some(deadline))]
            );

            if tick_first {
                assert_eq!(
                    session.handle(Event::Tick {
                        now: now + Duration::from_millis(500),
                    }),
                    vec![Action::Deadline(Some(deadline))]
                );
            }

            let actions = session.handle(Event::ManagerAppeared);
            let (token, binding) = only_bind(&actions);
            assert_eq!(binding, COMBO_A);
            assert_eq!(actions.len(), 1);

            let actions = session.handle(Event::Bound { token });
            assert_eq!(
                actions,
                vec![
                    Action::Complete {
                        request: RequestToken(1),
                        outcome: KeybindRegistration::Registered,
                    },
                    Action::WakeWithRetries,
                    Action::Deadline(None),
                ]
            );
        }
    }

    #[test]
    fn a_deferred_request_is_bounded_by_the_deadline() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);

        let mut expiring = KeybindSession::new();
        assert_eq!(
            expiring.handle(request(1, COMBO_A, now)),
            vec![Action::Deadline(Some(deadline))]
        );
        assert_eq!(
            expiring.handle(Event::Tick { now: deadline }),
            vec![
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        assert_eq!(expiring.handle(Event::ManagerAppeared), vec![]);

        let mut appearing = KeybindSession::new();
        assert_eq!(
            appearing.handle(request(2, COMBO_B, now)),
            vec![Action::Deadline(Some(deadline))]
        );
        let actions = appearing.handle(Event::ManagerAppeared);
        let (token, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_B);
        assert_eq!(actions.len(), 1);
        assert_eq!(
            appearing.handle(Event::Tick {
                now: deadline - Duration::from_millis(1),
            }),
            vec![Action::Deadline(Some(deadline))]
        );
        assert_eq!(
            appearing.handle(Event::Tick { now: deadline }),
            vec![
                Action::Destroy { token },
                Action::Complete {
                    request: RequestToken(2),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
    }

    #[test]
    fn an_in_flight_bind_times_out_at_the_deadline_and_destroys_its_issued_token() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);

        let actions = session.handle(request(4, COMBO_A, now));
        assert_eq!(actions.len(), 2, "actions={actions:?}");
        let (token, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_A);
        assert_eq!(actions[1], Action::Deadline(Some(deadline)));

        assert_eq!(
            session.handle(Event::Tick {
                now: deadline - Duration::from_millis(1),
            }),
            vec![Action::Deadline(Some(deadline))]
        );
        assert_eq!(
            session.handle(Event::Tick { now: deadline }),
            vec![
                Action::Destroy { token },
                Action::Complete {
                    request: RequestToken(4),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        assert_eq!(session.handle(Event::ManagerAppeared), vec![]);
        assert_eq!(
            session.handle(Event::Tick { now: deadline }),
            vec![Action::Deadline(None)]
        );
    }

    #[test]
    fn deferred_waiting_does_not_spin_or_repeat_commands_before_the_deadline() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        let mut session = KeybindSession::new();

        assert_eq!(
            session.handle(request(1, COMBO_A, now)),
            vec![Action::Deadline(Some(deadline))]
        );
        for elapsed in [100, 250, 500, 750, 999] {
            assert_eq!(
                session.handle(Event::Tick {
                    now: now + Duration::from_millis(elapsed),
                }),
                vec![Action::Deadline(Some(deadline))]
            );
        }
    }

    #[test]
    fn a_request_binds_immediately_when_the_manager_is_present() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        let mut session = KeybindSession::new();
        assert_eq!(session.handle(Event::ManagerAppeared), vec![]);

        let actions = session.handle(request(7, COMBO_B, now));

        let (token, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_B);
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[1], Action::Deadline(Some(deadline)));

        assert_eq!(
            session.handle(Event::Bound { token }),
            vec![
                Action::Complete {
                    request: RequestToken(7),
                    outcome: KeybindRegistration::Registered,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
    }

    #[test]
    fn a_tick_reports_only_the_current_deadline_without_changing_the_session() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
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
                now: now + Duration::from_millis(500),
            }),
            vec![Action::Deadline(Some(deadline))]
        );
        assert_eq!(
            session.handle(Event::Bound { token }),
            vec![
                Action::Complete {
                    request: RequestToken(3),
                    outcome: KeybindRegistration::Registered,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        assert_eq!(
            session.handle(Event::Tick {
                now: now + Duration::from_secs(2),
            }),
            vec![Action::Deadline(None)]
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
                    Action::WakeWithRetries,
                    Action::Deadline(None),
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
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );

        assert_eq!(session.handle(Event::ConnectionLost), vec![]);
        assert_eq!(session.handle(Event::ManagerAppeared), vec![]);
    }

    #[test]
    fn a_superseded_revocation_destroys_and_re_requests_once_then_accepts_silently() {
        let now = Instant::now();
        let revoke_at = now + Duration::from_millis(200);
        let deadline = revoke_at + Duration::from_secs(1);
        let (mut session, original) = bound_session(COMBO_A, now);

        let actions = session.handle(revoked(original, RevokeReason::Superseded, revoke_at));
        assert_eq!(actions.len(), 3, "actions={actions:?}");
        assert_eq!(actions[0], Action::Destroy { token: original });
        let (rebound, binding) = only_bind(&actions[1..]);
        assert_eq!(binding, COMBO_A);
        assert_ne!(rebound, original);
        assert_eq!(actions[2], Action::Deadline(Some(deadline)));
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, Action::Complete { .. } | Action::WakeWithRetries)),
            "superseded revocation must not report an outcome: {actions:?}"
        );

        assert_eq!(
            session.handle(Event::Bound { token: rebound }),
            vec![Action::Deadline(None)],
            "a successful re-request must stay silent"
        );
        assert_eq!(
            session.handle(Event::Tick { now: deadline }),
            vec![Action::Deadline(None)]
        );
    }

    #[test]
    fn a_denied_superseded_re_request_reports_failed_and_does_not_retry() {
        let now = Instant::now();
        let revoke_at = now + Duration::from_millis(200);
        let deadline = revoke_at + Duration::from_secs(1);
        let (mut session, original) = bound_session(COMBO_A, now);

        let actions = session.handle(revoked(original, RevokeReason::Superseded, revoke_at));
        let (rebound, _) = only_bind(&actions[1..]);

        let actions = session.handle(Event::Denied {
            token: rebound,
            reason: DenyReason::NotPermitted,
        });
        assert_eq!(
            actions,
            vec![
                Action::Destroy { token: rebound },
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, Action::Bind { .. })),
            "a denied re-request must not loop: {actions:?}"
        );
        assert_eq!(
            session.handle(Event::Tick { now: deadline }),
            vec![Action::Deadline(None)]
        );
        assert_eq!(session.handle(Event::Bound { token: rebound }), vec![]);
    }

    #[test]
    fn a_timed_out_superseded_re_request_destroys_fails_and_clears_the_deadline() {
        let now = Instant::now();
        let revoke_at = now + Duration::from_millis(200);
        let deadline = revoke_at + Duration::from_secs(1);
        let (mut session, original) = bound_session(COMBO_A, now);

        let actions = session.handle(revoked(original, RevokeReason::Superseded, revoke_at));
        let (rebound, _) = only_bind(&actions[1..]);

        assert_eq!(
            session.handle(Event::Tick {
                now: deadline - Duration::from_millis(1),
            }),
            vec![Action::Deadline(Some(deadline))]
        );
        assert_eq!(
            session.handle(Event::Tick { now: deadline }),
            vec![
                Action::Destroy { token: rebound },
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        assert_eq!(
            session.handle(Event::Tick { now: deadline }),
            vec![Action::Deadline(None)]
        );
        assert_eq!(session.handle(Event::Bound { token: rebound }), vec![]);
    }

    #[test]
    fn a_superseded_revocation_without_a_bound_combo_is_ignored() {
        let now = Instant::now();
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, now));
        let (token, _) = only_bind(&actions);

        assert_eq!(
            session.handle(revoked(token, RevokeReason::Superseded, now)),
            vec![]
        );
        assert_eq!(
            session.handle(Event::Bound { token }),
            vec![
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Registered,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
    }

    #[test]
    fn the_revocation_reason_table_destroys_clears_and_reports_by_reason() {
        for reason in [
            RevokeReason::Superseded,
            RevokeReason::Removed,
            RevokeReason::NotPermitted,
            RevokeReason::Unknown,
        ] {
            let now = Instant::now();
            let (mut session, original) = bound_session(COMBO_A, now);
            let actions = session.handle(revoked(original, reason, now));

            if reason == RevokeReason::Superseded {
                assert_eq!(actions[0], Action::Destroy { token: original });
                let (rebound, binding) = only_bind(&actions[1..]);
                assert_eq!(binding, COMBO_A, "reason={reason:?}");
                assert_ne!(rebound, original, "reason={reason:?}");
                assert_eq!(actions.len(), 3, "reason={reason:?}");
                assert_eq!(
                    actions[2],
                    Action::Deadline(Some(now + Duration::from_secs(1)))
                );
                assert!(
                    !actions.iter().any(|action| matches!(
                        action,
                        Action::Complete { .. } | Action::WakeWithRetries
                    )),
                    "reason={reason:?}"
                );
                continue;
            }

            assert_eq!(
                actions,
                vec![
                    Action::LogRevocation,
                    Action::Destroy { token: original },
                    Action::Complete {
                        request: RequestToken(1),
                        outcome: KeybindRegistration::Failed,
                    },
                    Action::WakeWithRetries,
                ],
                "reason={reason:?}"
            );
            assert_eq!(session.handle(Event::Pressed { token: original }), vec![]);
            assert_eq!(
                session.handle(Event::Tick {
                    now: now + Duration::from_secs(2),
                }),
                vec![Action::Deadline(None)],
                "reason={reason:?}"
            );
            assert_eq!(session.handle(Event::ConnectionLost), vec![]);
            assert_eq!(session.handle(Event::ManagerAppeared), vec![]);
            assert_eq!(
                session.handle(Event::Tick {
                    now: now + Duration::from_secs(3),
                }),
                vec![Action::Deadline(None)],
                "reason={reason:?}"
            );

            let fresh = now + Duration::from_secs(4);
            let actions = session.handle(request(2, COMBO_B, fresh));
            let (token, binding) = only_bind(&actions);
            assert_eq!(binding, COMBO_B, "reason={reason:?}");
            assert_eq!(
                actions,
                vec![
                    Action::Bind { token, binding },
                    Action::Deadline(Some(fresh + Duration::from_secs(1))),
                ],
                "reason={reason:?}"
            );
            assert_eq!(
                session.handle(Event::Bound { token }),
                vec![
                    Action::Complete {
                        request: RequestToken(2),
                        outcome: KeybindRegistration::Registered,
                    },
                    Action::WakeWithRetries,
                    Action::Deadline(None),
                ],
                "reason={reason:?}"
            );
        }
    }

    #[test]
    fn a_new_request_destroys_the_issued_hotkey_and_retains_the_bound_combo_for_reconnect() {
        let now = Instant::now();
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, now));
        let (first, _) = only_bind(&actions);
        session.handle(Event::Bound { token: first });

        let actions = session.handle(request(2, COMBO_B, now));

        assert_eq!(actions.len(), 3);
        assert_eq!(actions[0], Action::Destroy { token: first });
        let (second, binding) = only_bind(&actions[1..]);
        assert_eq!(binding, COMBO_B);
        assert_ne!(second, first);
        assert_eq!(
            actions[2],
            Action::Deadline(Some(now + Duration::from_secs(1)))
        );

        assert_eq!(
            session.handle(Event::ConnectionLost),
            vec![
                Action::Complete {
                    request: RequestToken(2),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        let actions = session.handle(Event::ManagerAppeared);
        let (rebound, binding) = only_bind(&actions);
        assert_eq!(actions.len(), 1, "actions={actions:?}");
        assert_eq!(binding, COMBO_A);
        assert_ne!(rebound, first);
        assert_ne!(rebound, second);
    }

    #[test]
    fn a_reconnect_rebind_after_a_lost_pending_request_uses_the_retained_combo() {
        let now = Instant::now();
        let (mut session, original) = bound_session(COMBO_A, now);
        let actions = session.handle(request(2, COMBO_B, now));
        let (pending, _) = only_bind(&actions[1..]);

        assert_eq!(
            session.handle(Event::ConnectionLost),
            vec![
                Action::Complete {
                    request: RequestToken(2),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        let actions = session.handle(Event::ManagerAppeared);
        let (rebound, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_A);
        assert_eq!(actions.len(), 1, "actions={actions:?}");
        assert_ne!(rebound, original);
        assert_ne!(rebound, pending);
        assert_eq!(
            session.handle(Event::Bound { token: rebound }),
            vec![],
            "the reconnect rebind must stay silent"
        );

        assert_eq!(session.handle(Event::ConnectionLost), vec![]);
        let actions = session.handle(Event::ManagerAppeared);
        let (next, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_A);
        assert_ne!(next, rebound);
    }

    #[test]
    fn a_rebind_request_ignores_a_superseded_revocation_for_its_in_flight_token() {
        let now = Instant::now();
        let (mut session, pending) = bound_then_pending(now);

        assert_eq!(
            session.handle(revoked(pending, RevokeReason::Superseded, now)),
            vec![]
        );
        assert_eq!(
            session.handle(Event::Bound { token: pending }),
            vec![
                Action::Complete {
                    request: RequestToken(2),
                    outcome: KeybindRegistration::Registered,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
    }

    #[test]
    fn a_lost_superseded_re_request_reports_failed_and_reconnect_rebinds_the_retained_combo() {
        let now = Instant::now();
        let revoke_at = now + Duration::from_millis(200);
        let (mut session, original) = bound_session(COMBO_A, now);
        let actions = session.handle(revoked(original, RevokeReason::Superseded, revoke_at));
        let (re_requested, _) = only_bind(&actions[1..]);

        assert_eq!(
            session.handle(Event::ConnectionLost),
            vec![
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        let actions = session.handle(Event::ManagerAppeared);
        let (rebound, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_A);
        assert_eq!(actions.len(), 1, "actions={actions:?}");
        assert_ne!(rebound, re_requested);
        assert_eq!(session.handle(Event::Bound { token: rebound }), vec![]);
    }

    #[test]
    fn a_revocation_after_a_reconnect_rebind_reports_failed() {
        let now = Instant::now();
        let revoke_at = now + Duration::from_millis(200);
        let (mut session, original) = bound_session(COMBO_A, now);
        let actions = session.handle(revoked(original, RevokeReason::Superseded, revoke_at));
        only_bind(&actions[1..]);
        session.handle(Event::ConnectionLost);
        let actions = session.handle(Event::ManagerAppeared);
        let (rebound, _) = only_bind(&actions);
        assert_eq!(session.handle(Event::Bound { token: rebound }), vec![]);

        let actions = session.handle(revoked(
            rebound,
            RevokeReason::Removed,
            revoke_at + Duration::from_secs(2),
        ));
        assert_eq!(
            actions,
            vec![
                Action::LogRevocation,
                Action::Destroy { token: rebound },
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
            ]
        );
    }

    #[test]
    fn a_deferred_request_interrupted_by_connection_loss_reports_failed() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        let mut session = KeybindSession::new();

        assert_eq!(
            session.handle(request(1, COMBO_A, now)),
            vec![Action::Deadline(Some(deadline))]
        );
        assert_eq!(
            session.handle(Event::ConnectionLost),
            vec![
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        assert_eq!(session.handle(Event::ManagerAppeared), vec![]);
    }

    #[test]
    fn denial_of_a_pending_rebind_clears_the_retained_combo() {
        let now = Instant::now();
        let (mut session, pending) = bound_then_pending(now);

        assert_eq!(
            session.handle(Event::Denied {
                token: pending,
                reason: DenyReason::AlreadyBound,
            }),
            vec![
                Action::Destroy { token: pending },
                Action::Complete {
                    request: RequestToken(2),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        assert_eq!(session.handle(Event::ConnectionLost), vec![]);
        assert_eq!(session.handle(Event::ManagerAppeared), vec![]);
    }

    #[test]
    fn timeout_of_a_pending_rebind_clears_the_retained_combo() {
        let now = Instant::now();
        let (mut session, pending) = bound_then_pending(now);

        assert_eq!(
            session.handle(Event::Tick {
                now: now + Duration::from_secs(1),
            }),
            vec![
                Action::Destroy { token: pending },
                Action::Complete {
                    request: RequestToken(2),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        assert_eq!(session.handle(Event::ConnectionLost), vec![]);
        assert_eq!(session.handle(Event::ManagerAppeared), vec![]);
    }

    #[test]
    fn a_disconnected_request_fails_immediately_and_keeps_the_retained_combo_for_reconnect() {
        let now = Instant::now();
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, now));
        let (original, _) = only_bind(&actions);
        session.handle(Event::Bound { token: original });
        assert_eq!(session.handle(Event::ConnectionLost), vec![]);

        assert_eq!(
            session.handle(request(2, COMBO_B, now)),
            vec![
                Action::Complete {
                    request: RequestToken(2),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
            ]
        );

        let actions = session.handle(Event::ManagerAppeared);
        let (rebound, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_A);
        assert_ne!(rebound, original);
        assert_eq!(actions.len(), 1);
    }

    #[test]
    fn a_connected_session_defers_requests_again_instead_of_failing_them() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        let mut session = KeybindSession::new();
        session.handle(Event::ConnectionLost);
        assert_eq!(session.handle(Event::Connected), vec![]);

        assert_eq!(
            session.handle(request(1, COMBO_A, now)),
            vec![Action::Deadline(Some(deadline))]
        );
        let actions = session.handle(Event::ManagerAppeared);
        let (token, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_A);
        assert_eq!(
            session.handle(Event::Bound { token }),
            vec![
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Registered,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
    }

    #[test]
    fn connection_loss_fails_a_pending_request_and_reconnect_rebinds_the_bound_combo() {
        let now = Instant::now();
        let mut pending = KeybindSession::new();
        pending.handle(Event::ManagerAppeared);
        let actions = pending.handle(request(9, COMBO_B, now));
        only_bind(&actions);
        assert_eq!(
            pending.handle(Event::ConnectionLost),
            vec![
                Action::Complete {
                    request: RequestToken(9),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        assert_eq!(pending.handle(Event::ManagerAppeared), vec![]);

        let mut retained = KeybindSession::new();
        retained.handle(Event::ManagerAppeared);
        let actions = retained.handle(request(1, COMBO_A, now));
        let (original, _) = only_bind(&actions);
        retained.handle(Event::Bound { token: original });
        assert_eq!(retained.handle(Event::ConnectionLost), vec![]);

        let actions = retained.handle(Event::ManagerAppeared);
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
    fn a_newer_deferred_request_silently_supersedes_the_older_deferred_one() {
        let now = Instant::now();
        let newer = now + Duration::from_millis(100);
        let new_deadline = newer + Duration::from_secs(1);
        let mut session = KeybindSession::new();

        assert_eq!(
            session.handle(request(1, COMBO_A, now)),
            vec![Action::Deadline(Some(now + Duration::from_secs(1)))]
        );
        assert_eq!(
            session.handle(request(2, COMBO_B, newer)),
            vec![Action::Deadline(Some(new_deadline))]
        );
        assert_eq!(
            session.handle(Event::Tick {
                now: now + Duration::from_secs(1),
            }),
            vec![Action::Deadline(Some(new_deadline))]
        );

        let actions = session.handle(Event::ManagerAppeared);
        let (token, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_B);
        assert_eq!(actions.len(), 1, "actions={actions:?}");
        assert_eq!(
            session.handle(Event::Bound { token }),
            vec![
                Action::Complete {
                    request: RequestToken(2),
                    outcome: KeybindRegistration::Registered,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
    }

    #[test]
    fn a_newer_in_flight_request_silently_supersedes_the_older_one() {
        let now = Instant::now();
        let newer = now + Duration::from_millis(100);
        let new_deadline = newer + Duration::from_secs(1);
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, now));
        let (old_token, _) = only_bind(&actions);

        let actions = session.handle(request(2, COMBO_B, newer));
        assert_eq!(actions.len(), 3, "actions={actions:?}");
        assert_eq!(actions[0], Action::Destroy { token: old_token });
        let Action::Bind {
            token: new_token,
            binding,
        } = actions[1]
        else {
            panic!("expected a bind after destroy: {actions:?}");
        };
        assert_eq!(binding, COMBO_B);
        assert_ne!(new_token, old_token);
        assert_eq!(actions[2], Action::Deadline(Some(new_deadline)));
        let destroy_index = actions
            .iter()
            .position(|action| *action == Action::Destroy { token: old_token })
            .expect("expected a destroy of the issued token");
        let bind_index = actions
            .iter()
            .position(|action| {
                matches!(
                    action,
                    Action::Bind {
                        token,
                        ..
                    } if *token == new_token
                )
            })
            .expect("expected a bind of the new token");
        assert!(
            destroy_index < bind_index,
            "expected destroy before bind: {actions:?}"
        );
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, Action::Complete { .. } | Action::WakeWithRetries)),
            "superseding must not report the older request: {actions:?}"
        );

        assert_eq!(session.handle(Event::Bound { token: old_token }), vec![]);
        assert_eq!(
            session.handle(Event::Bound { token: new_token }),
            vec![
                Action::Complete {
                    request: RequestToken(2),
                    outcome: KeybindRegistration::Registered,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
    }

    #[test]
    fn a_request_after_reconnect_destroys_the_rebound_token() {
        let now = Instant::now();
        let mut session = KeybindSession::new();
        session.handle(Event::ManagerAppeared);
        let actions = session.handle(request(1, COMBO_A, now));
        let (original, _) = only_bind(&actions);
        session.handle(Event::Bound { token: original });
        session.handle(Event::ConnectionLost);

        let actions = session.handle(Event::ManagerAppeared);
        let (reconnect_token, reconnect_binding) = only_bind(&actions);
        assert_eq!(reconnect_binding, COMBO_A);

        let actions = session.handle(request(2, COMBO_B, now));
        assert_eq!(actions.len(), 3, "actions={actions:?}");
        assert_eq!(
            actions[0],
            Action::Destroy {
                token: reconnect_token
            }
        );
        let (token, binding) = only_bind(&actions[1..]);
        assert_eq!(binding, COMBO_B);
        assert_ne!(token, reconnect_token);
        assert_ne!(token, original);
        assert_eq!(
            actions[2],
            Action::Deadline(Some(now + Duration::from_secs(1)))
        );
        assert_eq!(
            session.handle(Event::Bound { token }),
            vec![
                Action::Complete {
                    request: RequestToken(2),
                    outcome: KeybindRegistration::Registered,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
    }

    #[test]
    fn every_async_outcome_completes_before_waking() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);

        let mut bound = KeybindSession::new();
        bound.handle(Event::ManagerAppeared);
        let actions = bound.handle(request(1, COMBO_A, now));
        let (token, _) = only_bind(&actions);
        assert_eq!(
            bound.handle(Event::Bound { token }),
            vec![
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Registered,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );

        let mut denied = KeybindSession::new();
        denied.handle(Event::ManagerAppeared);
        let actions = denied.handle(request(2, COMBO_A, now));
        let (token, _) = only_bind(&actions);
        assert_eq!(
            denied.handle(Event::Denied {
                token,
                reason: DenyReason::NotPermitted,
            }),
            vec![
                Action::Destroy { token },
                Action::Complete {
                    request: RequestToken(2),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );

        let mut timed_out = KeybindSession::new();
        timed_out.handle(Event::ManagerAppeared);
        let actions = timed_out.handle(request(3, COMBO_A, now));
        let (token, _) = only_bind(&actions);
        assert_eq!(
            timed_out.handle(Event::Tick { now: deadline }),
            vec![
                Action::Destroy { token },
                Action::Complete {
                    request: RequestToken(3),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );

        let mut lost = KeybindSession::new();
        lost.handle(Event::ManagerAppeared);
        let actions = lost.handle(request(4, COMBO_A, now));
        only_bind(&actions);
        assert_eq!(
            lost.handle(Event::ConnectionLost),
            vec![
                Action::Complete {
                    request: RequestToken(4),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
    }

    fn binding_events_for_token(token: BindingToken, now: Instant) -> Vec<Event> {
        let mut events = vec![
            Event::Bound { token },
            Event::Pressed { token },
            Event::Released { token },
        ];
        for reason in [
            DenyReason::AlreadyBound,
            DenyReason::NotPermitted,
            DenyReason::Invalid,
            DenyReason::Unknown,
        ] {
            events.push(Event::Denied { token, reason });
        }
        for reason in [
            RevokeReason::Removed,
            RevokeReason::Superseded,
            RevokeReason::NotPermitted,
            RevokeReason::Unknown,
        ] {
            events.push(revoked(token, reason, now));
        }
        events
    }

    #[test]
    fn stale_events_for_a_superseded_token_are_ignored_without_corrupting_the_current_request() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        for stale in binding_events_for_token(BindingToken(1), now) {
            let mut session = KeybindSession::new();
            session.handle(Event::ManagerAppeared);
            let actions = session.handle(request(1, COMBO_A, now));
            let (old_token, _) = only_bind(&actions);
            assert_eq!(old_token, BindingToken(1));
            let actions = session.handle(request(2, COMBO_B, now));
            let (new_token, binding) = only_bind(&actions[1..]);
            assert_eq!(binding, COMBO_B);
            assert_ne!(new_token, old_token);

            assert_eq!(
                session.handle(stale),
                vec![],
                "stale event {stale:?} should be ignored"
            );
            assert_eq!(
                session.handle(Event::Tick {
                    now: now + Duration::from_millis(1),
                }),
                vec![Action::Deadline(Some(deadline))],
                "stale event {stale:?} should not disturb the deadline"
            );
            assert_eq!(
                session.handle(Event::Bound { token: new_token }),
                vec![
                    Action::Complete {
                        request: RequestToken(2),
                        outcome: KeybindRegistration::Registered,
                    },
                    Action::WakeWithRetries,
                    Action::Deadline(None),
                ],
                "stale event {stale:?} should leave the current request completable"
            );
        }
    }

    #[test]
    fn stale_events_for_a_timed_out_token_are_ignored_and_a_later_request_still_works() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        for stale in binding_events_for_token(BindingToken(1), now) {
            let mut session = KeybindSession::new();
            session.handle(Event::ManagerAppeared);
            let actions = session.handle(request(1, COMBO_A, now));
            let (old_token, _) = only_bind(&actions);
            assert_eq!(old_token, BindingToken(1));
            assert_eq!(
                session.handle(Event::Tick { now: deadline }),
                vec![
                    Action::Destroy { token: old_token },
                    Action::Complete {
                        request: RequestToken(1),
                        outcome: KeybindRegistration::Failed,
                    },
                    Action::WakeWithRetries,
                    Action::Deadline(None),
                ]
            );

            assert_eq!(
                session.handle(stale),
                vec![],
                "stale event {stale:?} after timeout should be ignored"
            );
            assert_eq!(
                session.handle(Event::Tick { now: deadline }),
                vec![Action::Deadline(None)],
                "stale event {stale:?} after timeout should not revive a deadline"
            );

            let later = now + Duration::from_secs(2);
            let later_deadline = later + Duration::from_secs(1);
            let actions = session.handle(request(2, COMBO_B, later));
            let (new_token, binding) = only_bind(&actions);
            assert_eq!(binding, COMBO_B);
            assert_ne!(new_token, old_token);
            assert_eq!(actions.len(), 2, "actions={actions:?}");
            assert_eq!(actions[1], Action::Deadline(Some(later_deadline)));
            assert_eq!(
                session.handle(Event::Bound { token: new_token }),
                vec![
                    Action::Complete {
                        request: RequestToken(2),
                        outcome: KeybindRegistration::Registered,
                    },
                    Action::WakeWithRetries,
                    Action::Deadline(None),
                ],
                "stale event {stale:?} after timeout should not affect a later request"
            );
        }
    }

    #[test]
    fn stale_events_after_denial_revocation_replacement_and_connection_loss_are_ignored() {
        let now = Instant::now();

        let mut denied = KeybindSession::new();
        denied.handle(Event::ManagerAppeared);
        let actions = denied.handle(request(1, COMBO_A, now));
        let (denied_token, _) = only_bind(&actions);
        assert_eq!(
            denied.handle(Event::Denied {
                token: denied_token,
                reason: DenyReason::AlreadyBound,
            }),
            vec![
                Action::Destroy {
                    token: denied_token,
                },
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Failed,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );
        for stale in binding_events_for_token(denied_token, now) {
            assert_eq!(
                denied.handle(stale),
                vec![],
                "stale event {stale:?} after denial should be ignored"
            );
        }
        let actions = denied.handle(request(2, COMBO_B, now));
        let (next_token, binding) = only_bind(&actions);
        assert_eq!(binding, COMBO_B);
        assert_eq!(
            denied.handle(Event::Bound { token: next_token }),
            vec![
                Action::Complete {
                    request: RequestToken(2),
                    outcome: KeybindRegistration::Registered,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
        );

        let mut revoked_session = KeybindSession::new();
        revoked_session.handle(Event::ManagerAppeared);
        let actions = revoked_session.handle(request(1, COMBO_A, now));
        let (original, _) = only_bind(&actions);
        revoked_session.handle(Event::Bound { token: original });
        let actions = revoked_session.handle(revoked(original, RevokeReason::Superseded, now));
        let (replacement, _) = only_bind(&actions[1..]);
        for stale in binding_events_for_token(original, now) {
            assert_eq!(
                revoked_session.handle(stale),
                vec![],
                "stale event {stale:?} after re-bind should be ignored"
            );
        }
        assert_eq!(
            revoked_session.handle(Event::Bound { token: replacement }),
            vec![Action::Deadline(None)]
        );

        let mut reconnected = KeybindSession::new();
        reconnected.handle(Event::ManagerAppeared);
        let actions = reconnected.handle(request(1, COMBO_A, now));
        let (original, _) = only_bind(&actions);
        reconnected.handle(Event::Bound { token: original });
        assert_eq!(reconnected.handle(Event::ConnectionLost), vec![]);
        let actions = reconnected.handle(Event::ManagerAppeared);
        let (replacement, _) = only_bind(&actions);
        for stale in binding_events_for_token(original, now) {
            assert_eq!(
                reconnected.handle(stale),
                vec![],
                "stale event {stale:?} after reconnect should be ignored"
            );
        }
        assert_eq!(
            reconnected.handle(Event::Bound { token: replacement }),
            vec![]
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
            vec![
                Action::Complete {
                    request: RequestToken(1),
                    outcome: KeybindRegistration::Registered,
                },
                Action::WakeWithRetries,
                Action::Deadline(None),
            ]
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

        let actions = session.handle(revoked(second, RevokeReason::Superseded, now));
        let (third, _) = only_bind(&actions[1..]);
        assert_eq!(
            session.handle(Event::Bound { token: third }),
            vec![Action::Deadline(None)]
        );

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
