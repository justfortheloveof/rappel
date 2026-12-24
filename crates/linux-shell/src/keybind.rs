//! The global keybind: the mapping from the typed combo to protocol bits,
//! and the adapter thread that owns the Wayland connection and the ephemeral
//! `vicinae_hotkey_v1` binding.
//!
//! The mapping layer is pure and headless-tested. The adapter thread is the
//! single owner of the connection: commands arrive over a channel, events are
//! dispatched on this thread, and accepted registration outcomes travel back
//! over a drain channel. The thread survives connection loss with the same
//! backoff the clipboard monitor uses, and re-binds the combo that was live
//! before the loss, so a registration survives a compositor restart within
//! the session.
//!
//! Tests never touch the real socket: the Hyprland gate is injected at the
//! shell, and the live protocol behaviour is verified manually on the target
//! desktop.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use wayland_client::backend::WaylandError;
use wayland_client::protocol::{
    wl_display::{self, WlDisplay},
    wl_registry::{self, WlRegistry},
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

use rappel_core::{
    Keybind, KeybindKey, KeybindModifiers, KeybindRegistration, ShellError, WakeSignal,
};

pub(crate) use crate::keybind_session::Binding;
use crate::keybind_session::{
    Action, BindingToken, DenyReason as SessionDenyReason, Event, KeybindSession,
    RevokeReason as SessionRevokeReason,
};
use crate::platform;
use crate::vicinae::vicinae_hotkey_manager_v1::VicinaeHotkeyManagerV1;
use crate::vicinae::vicinae_hotkey_v1::{
    self, DenyReason as ProtocolDenyReason, RevokeReason as ProtocolRevokeReason, VicinaeHotkeyV1,
};

/// The protocol's `modifiers` bitfield: fixed, keymap-independent semantic
/// bits. The lock modifiers are never part of a binding and are ignored when
/// the compositor matches.
const MODIFIER_SHIFT: u32 = 1;
const MODIFIER_CTRL: u32 = 2;
const MODIFIER_ALT: u32 = 4;
const MODIFIER_SUPER: u32 = 8;

/// The advisory identity of this client on every bind request. The app_id
/// matches the window class; the description says what the keybind does. Both
/// are advisory strings the compositor may show or ignore.
const APP_ID: &str = "Rappel";
const DESCRIPTION: &str = "Toggle the Rappel window";

/// The interface name the registry globals are matched against.
const MANAGER_INTERFACE: &str = "vicinae_hotkey_manager_v1";

/// The interval at which the thread wakes to poll for commands and to read
/// the socket. It doubles as the blocking wait on the command channel; the
/// latency is imperceptible next to the frame budget it feeds.
const COMMAND_POLL: Duration = Duration::from_millis(10);

/// The wake retries run after a registration outcome or press is posted, on
/// a short-lived waker thread spawned for it, so the wakes land at ~0 ms,
/// ~0.5 s and ~1.5 s. The retries are a safety net for the case where a wake
/// is swallowed while no deadline cycle is armed; each retry is a cheap no-op
/// once the frame loop has already drained the outcome.
const WAKE_RETRIES: [Duration; 2] = [Duration::from_millis(500), Duration::from_secs(1)];

/// The slice of a reconnect backoff during which the command channel is
/// polled: commands drain promptly and shutdown is noticed within one slice.
const BACKOFF_COMMAND_POLL: Duration = Duration::from_millis(50);

/// Maps the typed combo to the protocol wire form.
///
/// The mapping is total — there is no client-side denylist, mirroring
/// Windows: a zero-modifier or Shift-only combo is mapped like any other, and
/// a compositor that disallows it rejects it through the `denied` event
/// (`not_permitted`), which flows through the ordinary failure path. Lock-key
/// triggers are legal keysyms and are never filtered.
pub(crate) fn binding_for(keybind: &Keybind) -> Binding {
    Binding {
        keysym: keysym_for(keybind.key()),
        modifiers: modifiers_for(keybind.modifiers()),
    }
}

fn modifiers_for(modifiers: KeybindModifiers) -> u32 {
    let mut bits = 0;
    if modifiers.shift {
        bits |= MODIFIER_SHIFT;
    }
    if modifiers.ctrl {
        bits |= MODIFIER_CTRL;
    }
    if modifiers.alt {
        bits |= MODIFIER_ALT;
    }
    // The model's `win` is the protocol's Super/Logo bit on every path.
    if modifiers.win {
        bits |= MODIFIER_SUPER;
    }
    bits
}

/// The trigger key as an unshifted XKB keysym. The table is exhaustive; a new
/// model key fails the build until it is mapped here.
///
/// Recorded collisions and deliberate choices:
/// - `IntlBackslash` collapses onto `Backslash`: the two model variants share
///   one keysym (0x5c), so registering the "other" one is denied as already
///   bound. Nothing in this shell can tell them apart on the wire.
/// - `MediaPlayPause` has no single keysym; it maps to `XF86_AudioPlay`, the
///   same choice `global-hotkey` makes for its play key.
/// - `LaunchApp1`/`LaunchApp2` follow the X11 convention the winit backend
///   uses: `XF86_MyComputer` and `XF86_Calculator`.
fn keysym_for(key: KeybindKey) -> u32 {
    use xkeysym::key;
    match key {
        KeybindKey::KeyA => key::a,
        KeybindKey::KeyB => key::b,
        KeybindKey::KeyC => key::c,
        KeybindKey::KeyD => key::d,
        KeybindKey::KeyE => key::e,
        KeybindKey::KeyF => key::f,
        KeybindKey::KeyG => key::g,
        KeybindKey::KeyH => key::h,
        KeybindKey::KeyI => key::i,
        KeybindKey::KeyJ => key::j,
        KeybindKey::KeyK => key::k,
        KeybindKey::KeyL => key::l,
        KeybindKey::KeyM => key::m,
        KeybindKey::KeyN => key::n,
        KeybindKey::KeyO => key::o,
        KeybindKey::KeyP => key::p,
        KeybindKey::KeyQ => key::q,
        KeybindKey::KeyR => key::r,
        KeybindKey::KeyS => key::s,
        KeybindKey::KeyT => key::t,
        KeybindKey::KeyU => key::u,
        KeybindKey::KeyV => key::v,
        KeybindKey::KeyW => key::w,
        KeybindKey::KeyX => key::x,
        KeybindKey::KeyY => key::y,
        KeybindKey::KeyZ => key::z,
        KeybindKey::Digit0 => key::_0,
        KeybindKey::Digit1 => key::_1,
        KeybindKey::Digit2 => key::_2,
        KeybindKey::Digit3 => key::_3,
        KeybindKey::Digit4 => key::_4,
        KeybindKey::Digit5 => key::_5,
        KeybindKey::Digit6 => key::_6,
        KeybindKey::Digit7 => key::_7,
        KeybindKey::Digit8 => key::_8,
        KeybindKey::Digit9 => key::_9,
        KeybindKey::F1 => key::F1,
        KeybindKey::F2 => key::F2,
        KeybindKey::F3 => key::F3,
        KeybindKey::F4 => key::F4,
        KeybindKey::F5 => key::F5,
        KeybindKey::F6 => key::F6,
        KeybindKey::F7 => key::F7,
        KeybindKey::F8 => key::F8,
        KeybindKey::F9 => key::F9,
        KeybindKey::F10 => key::F10,
        KeybindKey::F11 => key::F11,
        KeybindKey::F12 => key::F12,
        KeybindKey::F13 => key::F13,
        KeybindKey::F14 => key::F14,
        KeybindKey::F15 => key::F15,
        KeybindKey::F16 => key::F16,
        KeybindKey::F17 => key::F17,
        KeybindKey::F18 => key::F18,
        KeybindKey::F19 => key::F19,
        KeybindKey::F20 => key::F20,
        KeybindKey::F21 => key::F21,
        KeybindKey::F22 => key::F22,
        KeybindKey::F23 => key::F23,
        KeybindKey::F24 => key::F24,
        KeybindKey::ArrowUp => key::Up,
        KeybindKey::ArrowDown => key::Down,
        KeybindKey::ArrowLeft => key::Left,
        KeybindKey::ArrowRight => key::Right,
        KeybindKey::Backquote => key::grave,
        KeybindKey::Minus => key::minus,
        KeybindKey::Equal => key::equal,
        KeybindKey::BracketLeft => key::bracketleft,
        KeybindKey::BracketRight => key::bracketright,
        KeybindKey::Backslash => key::backslash,
        KeybindKey::Semicolon => key::semicolon,
        KeybindKey::Quote => key::apostrophe,
        KeybindKey::Comma => key::comma,
        KeybindKey::Period => key::period,
        KeybindKey::Slash => key::slash,
        // The collision the model carries: the same keysym as Backslash.
        KeybindKey::IntlBackslash => key::backslash,
        KeybindKey::Space => key::space,
        KeybindKey::Tab => key::Tab,
        KeybindKey::Enter => key::Return,
        KeybindKey::Backspace => key::BackSpace,
        KeybindKey::Insert => key::Insert,
        KeybindKey::Delete => key::Delete,
        KeybindKey::Home => key::Home,
        KeybindKey::End => key::End,
        KeybindKey::PageUp => key::Page_Up,
        KeybindKey::PageDown => key::Page_Down,
        // Lock keys are legal trigger keys; the protocol ignores their state
        // when matching, and this shell never filters them.
        KeybindKey::CapsLock => key::Caps_Lock,
        KeybindKey::NumLock => key::Num_Lock,
        KeybindKey::ScrollLock => key::Scroll_Lock,
        KeybindKey::PrintScreen => key::Print,
        KeybindKey::Pause => key::Pause,
        KeybindKey::ContextMenu => key::Menu,
        KeybindKey::NumpadAdd => key::KP_Add,
        KeybindKey::BrowserBack => key::XF86_Back,
        KeybindKey::BrowserForward => key::XF86_Forward,
        KeybindKey::BrowserRefresh => key::XF86_Refresh,
        KeybindKey::BrowserSearch => key::XF86_Search,
        KeybindKey::BrowserHome => key::XF86_HomePage,
        KeybindKey::BrowserFavorites => key::XF86_Favorites,
        KeybindKey::BrowserStop => key::XF86_Stop,
        // The deliberate choice: no single keysym exists for play+pause.
        KeybindKey::MediaPlayPause => key::XF86_AudioPlay,
        KeybindKey::MediaTrackNext => key::XF86_AudioNext,
        KeybindKey::MediaTrackPrevious => key::XF86_AudioPrev,
        KeybindKey::MediaStop => key::XF86_AudioStop,
        KeybindKey::AudioVolumeMute => key::XF86_AudioMute,
        KeybindKey::AudioVolumeDown => key::XF86_AudioLowerVolume,
        KeybindKey::AudioVolumeUp => key::XF86_AudioRaiseVolume,
        KeybindKey::LaunchMail => key::XF86_Mail,
        KeybindKey::LaunchApp1 => key::XF86_MyComputer,
        KeybindKey::LaunchApp2 => key::XF86_Calculator,
        KeybindKey::Help => key::Help,
        KeybindKey::Sleep => key::XF86_Sleep,
    }
}

/// Names a protocol reason value for the ERROR log line. A value the
/// protocol file defines is named by its wire string; a value it does not
/// define — a future addition the generated types cannot carry — arrives as
/// `WEnum::Unknown` and is named by its number. The fallback is expressed
/// once, here, for both reason enums.
fn reason_name<T: Copy>(reason: &WEnum<T>, wire_name: impl FnOnce(T) -> &'static str) -> String {
    match reason {
        WEnum::Value(value) => wire_name(*value).to_owned(),
        WEnum::Unknown(value) => format!("unknown ({value})"),
    }
}

/// Names a denial reason for the ERROR log line.
fn deny_reason_name(reason: &WEnum<ProtocolDenyReason>) -> String {
    reason_name(reason, |reason| match reason {
        ProtocolDenyReason::AlreadyBound => "already_bound",
        ProtocolDenyReason::NotPermitted => "not_permitted",
        ProtocolDenyReason::Invalid => "invalid",
    })
}

/// Names a revoke reason for the ERROR log line.
fn revoke_reason_name(reason: &WEnum<ProtocolRevokeReason>) -> String {
    reason_name(reason, |reason| match reason {
        ProtocolRevokeReason::Removed => "removed",
        ProtocolRevokeReason::Superseded => "superseded",
        ProtocolRevokeReason::NotPermitted => "not_permitted",
    })
}

fn session_deny_reason(reason: &WEnum<ProtocolDenyReason>) -> SessionDenyReason {
    match reason {
        WEnum::Value(ProtocolDenyReason::AlreadyBound) => SessionDenyReason::AlreadyBound,
        WEnum::Value(ProtocolDenyReason::NotPermitted) => SessionDenyReason::NotPermitted,
        WEnum::Value(ProtocolDenyReason::Invalid) => SessionDenyReason::Invalid,
        WEnum::Unknown(_) => SessionDenyReason::Unknown,
    }
}

/// Normalises wire revocation reasons into the session's abstract class. An
/// unrecognised value — a future addition — becomes `Unknown`, which the
/// session treats conservatively as "removed": no automatic re-request.
fn session_revoke_reason(reason: &WEnum<ProtocolRevokeReason>) -> SessionRevokeReason {
    match reason {
        WEnum::Value(ProtocolRevokeReason::Removed) => SessionRevokeReason::Removed,
        WEnum::Value(ProtocolRevokeReason::Superseded) => SessionRevokeReason::Superseded,
        WEnum::Value(ProtocolRevokeReason::NotPermitted) => SessionRevokeReason::NotPermitted,
        WEnum::Unknown(_) => SessionRevokeReason::Unknown,
    }
}

/// Commands from the UI to the keybind thread.
enum Command {
    Register { binding: Binding },
    Stop,
}

/// The thread and channels behind [`crate::LinuxShell`]'s keybind methods.
pub(crate) struct KeybindAdapter {
    commands: Sender<Command>,
    registrations: Receiver<KeybindRegistration>,
    pressed: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for KeybindAdapter {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl KeybindAdapter {
    /// Spawns the keybind thread. The thread connects on its own; a failure
    /// there reaches the caller only as a failed registration, never as a
    /// refused start.
    pub(crate) fn start(wake: WakeSignal) -> Result<Self, ShellError> {
        let pressed = Arc::new(AtomicBool::new(false));
        let stopping = Arc::new(AtomicBool::new(false));
        let thread_pressed = Arc::clone(&pressed);
        let thread_stopping = Arc::clone(&stopping);
        let (commands, command_rx) = mpsc::channel();
        let (registration_tx, registrations) = mpsc::channel();

        let thread = thread::Builder::new()
            .name("rappel-keybind".to_owned())
            .spawn(move || {
                run(
                    command_rx,
                    registration_tx,
                    thread_pressed,
                    thread_stopping,
                    wake,
                )
            })
            .map_err(|error| ShellError::Keybind(error.to_string()))?;

        Ok(Self {
            commands,
            registrations,
            pressed,
            stopping,
            thread: Some(thread),
        })
    }

    /// Builds an adapter whose command channel is already closed and whose
    /// registration drain holds the given outcomes, for deterministic
    /// ordering tests that must not spawn the keybind thread or touch a
    /// socket.
    #[cfg(test)]
    pub(crate) fn disconnected_with_registrations(
        outcomes: impl IntoIterator<Item = KeybindRegistration>,
    ) -> Self {
        let (commands, command_rx) = mpsc::channel();
        drop(command_rx);
        let (registration_tx, registrations) = mpsc::channel();
        for outcome in outcomes {
            registration_tx
                .send(outcome)
                .expect("the registration receiver is still open");
        }
        Self {
            commands,
            registrations,
            pressed: Arc::new(AtomicBool::new(false)),
            stopping: Arc::new(AtomicBool::new(false)),
            thread: None,
        }
    }

    /// Sends the register request without waiting for the compositor. Returns
    /// `None` when the request was accepted and its eventual outcome will
    /// arrive through the registration drain; returns
    /// `Some(KeybindRegistration::Failed)` when the command channel is
    /// unavailable.
    pub(crate) fn register(&mut self, binding: Binding) -> Option<KeybindRegistration> {
        match self.commands.send(Command::Register { binding }) {
            Ok(()) => None,
            Err(_) => {
                tracing::error!("global keybind command channel is unavailable");
                Some(KeybindRegistration::Failed)
            }
        }
    }

    /// Takes one press of the active combo, if any.
    pub(crate) fn try_take_keybind(&self) -> bool {
        take_press(&self.pressed)
    }

    /// Takes one asynchronous outcome — `Registered` or `Failed` — for a
    /// request the adapter accepted earlier.
    pub(crate) fn try_take_keybind_registration(&mut self) -> Option<KeybindRegistration> {
        self.registrations.try_recv().ok()
    }

    /// Stop-then-join; repeated calls do nothing. The binding is ephemeral:
    /// dropping the connection unbinds it, no unregister call exists.
    pub(crate) fn shutdown(&mut self) {
        self.stopping.store(true, Ordering::Release);
        let _ = self.commands.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Consumes the stored press flag, if any: the `Pressed` event stores the
/// flag and this reports whether a press was waiting, clearing it so each
/// press reaches the app exactly once.
fn take_press(pressed: &AtomicBool) -> bool {
    pressed.swap(false, Ordering::AcqRel)
}

/// Wakes immediately and runs the short retry schedule off the adapter thread:
/// the outcome has already been posted before this is called. The immediate
/// wake runs here even if the retry thread cannot spawn, so an accepted
/// outcome never depends on that spawn succeeding.
fn spawn_wake_schedule(wake: WakeSignal, stopping: Arc<AtomicBool>) {
    wake();
    let schedule = thread::Builder::new()
        .name("rappel-keybind-wake".to_owned())
        .spawn(move || {
            for delay in WAKE_RETRIES {
                if !platform::sleep_unless_stopped(delay, &stopping) {
                    return;
                }
                wake();
            }
        });
    if let Err(error) = schedule {
        tracing::error!("global keybind could not schedule the wake retries: {error}");
    }
}

/// The per-connection state the event handlers mutate.
struct KeybindState {
    session: KeybindSession,
    manager: Option<VicinaeHotkeyManagerV1>,
    hotkey: Option<(BindingToken, VicinaeHotkeyV1)>,
    pending_actions: Vec<Action>,
    next_deadline: Option<Instant>,
    pressed: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    wake: WakeSignal,
    registrations: Sender<KeybindRegistration>,
}

impl KeybindState {
    /// Feeds one abstract event to the session and holds its actions for the
    /// loop to execute after the current dispatch finishes.
    fn queue(&mut self, event: Event) {
        let actions = self.session.handle(event);
        self.pending_actions.extend(actions);
    }

    /// Feeds the clock to the session, logging one ERROR when a due deadline
    /// expires. The expiry tick's actions clear the stored deadline, so a
    /// timeout logs once per occurrence.
    fn tick(&mut self, now: Instant) {
        if self.next_deadline.is_some_and(|deadline| now >= deadline) {
            tracing::error!("global keybind registration timed out");
        }
        self.queue(Event::Tick { now });
    }

    /// Executes every action the session produced since the last run.
    fn act_on_actions(&mut self, qh: &QueueHandle<Self>) {
        for action in std::mem::take(&mut self.pending_actions) {
            self.execute(Some(qh), action);
        }
    }

    /// Executes one session action. Without a live queue (`qh == None`), only
    /// protocol-free effects apply: completions post to the drain, wakes run
    /// the retry schedule, and deadlines update the loop's next wait.
    fn execute(&mut self, qh: Option<&QueueHandle<Self>>, action: Action) {
        match action {
            Action::Bind { token, binding } => {
                if let Some(qh) = qh {
                    self.bind_hotkey(qh, token, binding);
                }
            }
            Action::Destroy { token } => {
                if qh.is_some() {
                    self.destroy_hotkey(token);
                }
            }
            Action::Complete { outcome } => self.complete_request(outcome),
            Action::Press => {
                if qh.is_some() {
                    self.pressed.store(true, Ordering::Release);
                }
            }
            Action::Wake => (self.wake)(),
            Action::WakeWithRetries => self.schedule_wake(),
            // Logging needs the compositor's message, so the revocation
            // translation handles this action at the point of dispatch.
            Action::LogRevocation => {}
            Action::Deadline(deadline) => self.next_deadline = deadline,
        }
    }

    fn schedule_wake(&self) {
        spawn_wake_schedule(Arc::clone(&self.wake), Arc::clone(&self.stopping));
    }

    /// Feeds one event to the session with no live connection and executes
    /// its offline actions directly, without requiring a Wayland queue.
    fn handle_offline(&mut self, event: Event) {
        for action in self.session.handle(event) {
            self.execute(None, action);
        }
    }

    /// Marks the session's connection restored before a fresh serve loop.
    fn connection_established(&mut self) {
        self.handle_offline(Event::Connected);
    }

    /// Sends one bind request. The seat is null — the binding covers every
    /// seat of the client, which is what most clients pass — and the app_id
    /// and description are advisory strings the compositor may show.
    fn bind_hotkey(&mut self, qh: &QueueHandle<Self>, token: BindingToken, binding: Binding) {
        let Some(manager) = self.manager.as_ref() else {
            return;
        };
        let hotkey = manager.bind(
            binding.keysym,
            binding.modifiers,
            None,
            APP_ID.to_owned(),
            DESCRIPTION.to_owned(),
            qh,
            token,
        );
        self.hotkey = Some((token, hotkey));
    }

    /// Destroying the compositor-side object releases its combination;
    /// dropping the proxy alone is invisible to the compositor.
    fn destroy_hotkey(&mut self, token: BindingToken) {
        if self
            .hotkey
            .as_ref()
            .is_some_and(|(current, _)| *current == token)
            && let Some((_, hotkey)) = self.hotkey.take()
        {
            hotkey.destroy();
        }
    }

    /// Posts one completed request outcome to the drain channel.
    fn complete_request(&mut self, outcome: KeybindRegistration) {
        let _ = self.registrations.send(outcome);
    }

    /// Posts the outcomes of interrupted pending requests and runs the
    /// session's offline actions, then drops the proxies tied to the dead
    /// connection. The dead connection has no queue to bind or destroy on, so
    /// completions, wakes and deadlines are the only effects that apply.
    fn lose_connection(&mut self) {
        self.pending_actions.clear();
        self.manager = None;
        self.hotkey = None;
        self.handle_offline(Event::ConnectionLost);
    }
}

/// Why a serve run ended.
enum ServeOutcome {
    /// A Stop command was processed.
    Stopped,
    /// The connection failed: the error's Display text, logged once here.
    Lost(String),
}

/// The keybind thread: connect, serve, and on loss log once, fail pending
/// requests, and retry with the clipboard monitor's backoff pattern while
/// draining commands so shutdown and offline requests are answered promptly.
fn run(
    commands: Receiver<Command>,
    registrations: Sender<KeybindRegistration>,
    pressed: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    wake: WakeSignal,
) {
    let mut state = KeybindState {
        session: KeybindSession::new(),
        manager: None,
        hotkey: None,
        pending_actions: Vec::new(),
        next_deadline: None,
        pressed,
        stopping: Arc::clone(&stopping),
        wake,
        registrations,
    };
    let mut backoff = platform::INITIAL_BACKOFF;
    // One ERROR per failure occurrence; the retries that follow stay quiet.
    // A successful connection closes the occurrence, so the next loss
    // announces itself anew.
    let mut failure_announced = false;

    while !stopping.load(Ordering::Acquire) {
        let connection = match Connection::connect_to_env() {
            Ok(connection) => {
                backoff = platform::INITIAL_BACKOFF;
                failure_announced = false;
                state.connection_established();
                connection
            }
            Err(error) => {
                if !failure_announced {
                    tracing::error!("global keybind could not connect to the compositor: {error}");
                    failure_announced = true;
                }
                state.lose_connection();
                if !wait_backoff(&commands, &mut state, &mut backoff, &stopping) {
                    break;
                }
                continue;
            }
        };

        match serve(&connection, &mut state, &commands, &stopping) {
            ServeOutcome::Stopped => break,
            ServeOutcome::Lost(error) => {
                if !failure_announced {
                    tracing::error!("global keybind connection lost: {error}");
                    failure_announced = true;
                }
                state.lose_connection();
                if !wait_backoff(&commands, &mut state, &mut backoff, &stopping) {
                    break;
                }
            }
        }
    }
}

/// Waits one backoff step in stoppable slices, doubling it for the next. The
/// wait polls the command channel so a Stop exits promptly and a Register
/// while offline fails immediately instead of queueing across the backoff.
/// The full backoff delay is preserved across drained commands.
fn wait_backoff(
    commands: &Receiver<Command>,
    state: &mut KeybindState,
    backoff: &mut Duration,
    stopping: &AtomicBool,
) -> bool {
    let delay = *backoff;
    *backoff = (*backoff * 2).min(platform::MAX_BACKOFF);
    let deadline = Instant::now() + delay;

    loop {
        if stopping.load(Ordering::Acquire) {
            return false;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return true;
        }
        match commands.recv_timeout(remaining.min(BACKOFF_COMMAND_POLL)) {
            Ok(Command::Stop) => return false,
            Ok(Command::Register { binding }) => {
                fail_disconnected_request(state, binding);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                return platform::sleep_unless_stopped(remaining, stopping);
            }
        }
    }
}

/// Fails one registration request received while disconnected: one ERROR
/// line, then the session's immediate failure posted to the drain and woken.
fn fail_disconnected_request(state: &mut KeybindState, binding: Binding) {
    tracing::error!("global keybind registration requested while disconnected from the compositor");
    state.handle_offline(Event::Request {
        binding,
        now: Instant::now(),
    });
}

/// The command-channel wait: the earlier of the poll interval and the next
/// session deadline, so a deferred request blocks without spinning.
fn command_wait(next_deadline: Option<Instant>, now: Instant) -> Duration {
    next_deadline
        .map(|deadline| deadline.saturating_duration_since(now).min(COMMAND_POLL))
        .unwrap_or(COMMAND_POLL)
}

/// Serves one connection: tick the session, dispatch events, act on what they
/// left, process one command, and read the socket without blocking beyond the
/// bounded command wait.
fn serve(
    connection: &Connection,
    state: &mut KeybindState,
    commands: &Receiver<Command>,
    stopping: &AtomicBool,
) -> ServeOutcome {
    let mut queue = connection.new_event_queue::<KeybindState>();
    let qh = queue.handle();
    let _display = connection.display();
    _display.get_registry(&qh, ());

    loop {
        // The shutdown flag outranks everything: a register waiting on the
        // manager must never hold the join hostage.
        if stopping.load(Ordering::Acquire) {
            return ServeOutcome::Stopped;
        }

        // Tick before dispatching so an expired deadline fails the request
        // before a late bound or denied event can be applied to it.
        state.tick(Instant::now());
        if let Err(error) = queue.dispatch_pending(state) {
            return ServeOutcome::Lost(error.to_string());
        }
        state.act_on_actions(&qh);

        let wait = command_wait(state.next_deadline, Instant::now());
        match commands.recv_timeout(wait) {
            Ok(Command::Stop) => return ServeOutcome::Stopped,
            Ok(Command::Register { binding }) => {
                // Expire a due deadline before accepting a new request.
                state.tick(Instant::now());
                state.act_on_actions(&qh);
                state.queue(Event::Request {
                    binding,
                    now: Instant::now(),
                });
                state.act_on_actions(&qh);
            }
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => {}
        }

        // A non-blocking socket read; `WouldBlock` simply means no data yet.
        if let Some(guard) = queue.prepare_read()
            && let Err(error) = guard.read()
        {
            let no_data = matches!(
                error,
                WaylandError::Io(ref io) if io.kind() == std::io::ErrorKind::WouldBlock
            );
            if !no_data {
                return ServeOutcome::Lost(error.to_string());
            }
        }
        if queue.flush().is_err() {
            return ServeOutcome::Lost("the connection stopped accepting writes".to_owned());
        }
    }
}

impl Dispatch<WlDisplay, ()> for KeybindState {
    fn event(
        _state: &mut Self,
        _proxy: &WlDisplay,
        _event: wl_display::Event,
        _data: &(),
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlRegistry, ()> for KeybindState {
    fn event(
        state: &mut Self,
        _proxy: &WlRegistry,
        event: wl_registry::Event,
        _data: &(),
        _connection: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
            && interface == MANAGER_INTERFACE
        {
            state.manager = Some(_proxy.bind(name, version.min(1), qh, ()));
            state.queue(Event::ManagerAppeared);
        }
    }
}

impl Dispatch<VicinaeHotkeyManagerV1, ()> for KeybindState {
    fn event(
        _state: &mut Self,
        _proxy: &VicinaeHotkeyManagerV1,
        _event: <VicinaeHotkeyManagerV1 as Proxy>::Event,
        _data: &(),
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<VicinaeHotkeyV1, BindingToken> for KeybindState {
    fn event(
        state: &mut Self,
        _proxy: &VicinaeHotkeyV1,
        event: vicinae_hotkey_v1::Event,
        data: &BindingToken,
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        use vicinae_hotkey_v1::Event as HotkeyEvent;
        let token = *data;
        // A stale event for a destroyed or superseded binding is ignored
        // before it can log or reach the session.
        if !state.session.is_current_binding_token(token) {
            return;
        }
        match event {
            HotkeyEvent::Bound => state.queue(Event::Bound { token }),
            HotkeyEvent::Denied { reason, message } => {
                // The ERROR carries Hyprland's message, which names the
                // conflicting bind and exists nowhere else.
                tracing::error!(
                    "global keybind denied ({}): {message}",
                    deny_reason_name(&reason)
                );
                state.queue(Event::Denied {
                    token,
                    reason: session_deny_reason(&reason),
                });
            }
            HotkeyEvent::Revoked { reason, message } => {
                let event = Event::Revoked {
                    token,
                    reason: session_revoke_reason(&reason),
                    now: Instant::now(),
                };
                for action in state.session.handle(event) {
                    if action == Action::LogRevocation {
                        tracing::error!(
                            "global keybind revoked ({}): {message}",
                            revoke_reason_name(&reason)
                        );
                    } else {
                        state.pending_actions.push(action);
                    }
                }
            }
            HotkeyEvent::Pressed { serial: _, time: _ } => {
                // The serial is an xdg-activation serial the app never
                // spends; only the activation itself matters.
                state.queue(Event::Pressed { token });
            }
            HotkeyEvent::Released { serial: _, time: _ } => {
                state.queue(Event::Released { token });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use wayland_client::WEnum;

    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    use rappel_core::{Keybind, KeybindKey, KeybindModifiers};

    use super::{
        Binding, COMMAND_POLL, binding_for, command_wait, deny_reason_name, revoke_reason_name,
        session_revoke_reason, take_press,
    };
    use crate::keybind_session::RevokeReason as SessionRevokeReason;
    use crate::vicinae::vicinae_hotkey_v1::{DenyReason, RevokeReason};

    fn combo(key: KeybindKey, modifiers: KeybindModifiers) -> Keybind {
        Keybind::new(modifiers, key)
    }

    fn none() -> KeybindModifiers {
        KeybindModifiers::default()
    }

    #[test]
    fn the_default_combo_maps_to_ctrl_alt_plus_the_h_keysym() {
        let binding = binding_for(&Keybind::default());
        assert_eq!(
            binding,
            Binding {
                keysym: 0x68,
                modifiers: 6,
            }
        );
    }

    #[test]
    fn each_modifier_contributes_its_own_bit() {
        let shift = combo(
            KeybindKey::KeyA,
            KeybindModifiers {
                shift: true,
                ..none()
            },
        );
        let ctrl = combo(
            KeybindKey::KeyA,
            KeybindModifiers {
                ctrl: true,
                ..none()
            },
        );
        let alt = combo(
            KeybindKey::KeyA,
            KeybindModifiers {
                alt: true,
                ..none()
            },
        );
        let win = combo(
            KeybindKey::KeyA,
            KeybindModifiers {
                win: true,
                ..none()
            },
        );
        assert_eq!(binding_for(&shift).modifiers, 1);
        assert_eq!(binding_for(&ctrl).modifiers, 2);
        assert_eq!(binding_for(&alt).modifiers, 4);
        // The model's win is the protocol's Super bit on every path.
        assert_eq!(binding_for(&win).modifiers, 8);
    }

    #[test]
    fn all_four_modifiers_combine_into_one_bitfield() {
        let modifiers = KeybindModifiers {
            ctrl: true,
            alt: true,
            shift: true,
            win: true,
        };
        assert_eq!(
            binding_for(&combo(KeybindKey::KeyS, modifiers)).modifiers,
            15
        );
    }

    #[test]
    fn a_zero_modifier_combo_is_mapped_and_left_for_the_compositor_to_deny() {
        // No client-side denylist: the mapping is total, and a compositor
        // that disallows the combo rejects it through the denied event.
        let binding = binding_for(&combo(KeybindKey::Backquote, none()));
        assert_eq!(
            binding,
            Binding {
                keysym: 0x60,
                modifiers: 0,
            }
        );
    }

    #[test]
    fn a_shift_only_combo_maps_to_the_shift_bit() {
        let modifiers = KeybindModifiers {
            shift: true,
            ..none()
        };
        let binding = binding_for(&combo(KeybindKey::KeyB, modifiers));
        assert_eq!(
            binding,
            Binding {
                keysym: 0x62,
                modifiers: 1,
            }
        );
    }

    #[test]
    fn a_function_key_maps_without_modifiers_and_the_compositor_excepts_it() {
        // Hyprland's policy excepts F1–F35 from the non-latching-modifier
        // rule; the mapping still maps the combo like any other.
        let binding = binding_for(&combo(KeybindKey::F5, none()));
        assert_eq!(
            binding,
            Binding {
                keysym: xkeysym::key::F5,
                modifiers: 0,
            }
        );
    }

    #[test]
    fn lock_keys_are_mapped_and_never_filtered() {
        for (key, keysym) in [
            (KeybindKey::CapsLock, xkeysym::key::Caps_Lock),
            (KeybindKey::NumLock, xkeysym::key::Num_Lock),
            (KeybindKey::ScrollLock, xkeysym::key::Scroll_Lock),
        ] {
            let binding = binding_for(&combo(
                key,
                KeybindModifiers {
                    alt: true,
                    ..none()
                },
            ));
            assert_eq!(binding.keysym, keysym);
            assert_eq!(binding.modifiers, 4);
        }
    }

    #[test]
    fn intl_backslash_collides_with_backslash_on_one_keysym() {
        let backslash = binding_for(&combo(KeybindKey::Backslash, none()));
        let intl = binding_for(&combo(KeybindKey::IntlBackslash, none()));
        assert_eq!(backslash.keysym, intl.keysym);
        assert_eq!(backslash.keysym, 0x5c);
    }

    #[test]
    fn media_play_pause_maps_to_the_deliberate_xf86_audioplay_choice() {
        let binding = binding_for(&combo(KeybindKey::MediaPlayPause, none()));
        assert_eq!(binding.keysym, xkeysym::key::XF86_AudioPlay);
    }

    #[test]
    fn print_screen_and_context_menu_map_to_print_and_menu() {
        assert_eq!(
            binding_for(&combo(KeybindKey::PrintScreen, none())).keysym,
            xkeysym::key::Print
        );
        assert_eq!(
            binding_for(&combo(KeybindKey::ContextMenu, none())).keysym,
            xkeysym::key::Menu
        );
    }

    #[test]
    fn letters_and_digits_map_to_their_unshifted_keysyms() {
        // The protocol takes the unshifted form: XKB_KEY_b, not XKB_KEY_B.
        assert_eq!(binding_for(&combo(KeybindKey::KeyB, none())).keysym, 0x62);
        assert_eq!(binding_for(&combo(KeybindKey::Digit7, none())).keysym, 0x37);
    }

    #[test]
    fn browser_media_and_launch_keys_map_to_their_xf86_keysyms() {
        for (key, keysym) in [
            (KeybindKey::BrowserBack, xkeysym::key::XF86_Back),
            (KeybindKey::BrowserHome, xkeysym::key::XF86_HomePage),
            (KeybindKey::MediaTrackNext, xkeysym::key::XF86_AudioNext),
            (
                KeybindKey::AudioVolumeDown,
                xkeysym::key::XF86_AudioLowerVolume,
            ),
            (KeybindKey::LaunchMail, xkeysym::key::XF86_Mail),
            (KeybindKey::LaunchApp1, xkeysym::key::XF86_MyComputer),
            (KeybindKey::LaunchApp2, xkeysym::key::XF86_Calculator),
            (KeybindKey::Help, xkeysym::key::Help),
            (KeybindKey::Sleep, xkeysym::key::XF86_Sleep),
        ] {
            assert_eq!(binding_for(&combo(key, none())).keysym, keysym, "{key:?}");
        }
    }

    #[test]
    fn every_model_key_maps_to_a_keysym() {
        // The exhaustive table is compile-checked; this asserts the model's
        // full key set stays mapped and distinct where it must be.
        let mapped: Vec<u32> = KeybindKey::ALL
            .iter()
            .map(|key| binding_for(&combo(*key, none())).keysym)
            .collect();
        assert_eq!(mapped.len(), KeybindKey::ALL.len());
        // The one documented collision: the two backslash variants.
        let collisions = mapped.len() - {
            let mut unique = mapped.clone();
            unique.sort_unstable();
            unique.dedup();
            unique.len()
        };
        assert_eq!(collisions, 1);
    }

    #[test]
    fn a_stored_press_is_taken_exactly_once() {
        let pressed = AtomicBool::new(true);
        assert!(take_press(&pressed));
        assert!(!take_press(&pressed));
    }

    #[test]
    fn no_stored_press_reports_no_press() {
        let pressed = AtomicBool::new(false);
        assert!(!take_press(&pressed));
    }

    #[test]
    fn the_command_wait_is_bounded_by_the_poll_interval_and_the_next_deadline() {
        let now = Instant::now();
        assert_eq!(command_wait(None, now), COMMAND_POLL);
        assert_eq!(
            command_wait(Some(now + Duration::from_secs(1)), now),
            COMMAND_POLL
        );
        assert_eq!(
            command_wait(Some(now + Duration::from_millis(2)), now),
            Duration::from_millis(2)
        );
        assert_eq!(command_wait(Some(now), now), Duration::ZERO);
    }

    #[test]
    fn denial_and_revocation_reasons_are_named_for_the_log_line() {
        assert_eq!(
            deny_reason_name(&WEnum::Value(
                DenyReason::try_from(0).expect("already_bound")
            )),
            "already_bound"
        );
        assert_eq!(
            deny_reason_name(&WEnum::Value(
                DenyReason::try_from(1).expect("not_permitted")
            )),
            "not_permitted"
        );
        assert_eq!(
            deny_reason_name(&WEnum::Value(DenyReason::try_from(2).expect("invalid"))),
            "invalid"
        );
        assert_eq!(deny_reason_name(&WEnum::Unknown(9)), "unknown (9)");

        assert_eq!(revoke_reason_name(&WEnum::Unknown(7)), "unknown (7)");
        assert_eq!(
            revoke_reason_name(&WEnum::Value(RevokeReason::try_from(0).expect("removed"))),
            "removed"
        );
        assert_eq!(
            revoke_reason_name(&WEnum::Value(
                RevokeReason::try_from(1).expect("superseded")
            )),
            "superseded"
        );
        assert_eq!(
            revoke_reason_name(&WEnum::Value(
                RevokeReason::try_from(2).expect("not_permitted")
            )),
            "not_permitted"
        );
    }

    #[test]
    fn wire_revocation_reasons_normalise_to_the_session_reason_class() {
        assert_eq!(
            session_revoke_reason(&WEnum::Value(RevokeReason::try_from(0).expect("removed"))),
            SessionRevokeReason::Removed
        );
        assert_eq!(
            session_revoke_reason(&WEnum::Value(
                RevokeReason::try_from(1).expect("superseded")
            )),
            SessionRevokeReason::Superseded
        );
        assert_eq!(
            session_revoke_reason(&WEnum::Value(
                RevokeReason::try_from(2).expect("not_permitted")
            )),
            SessionRevokeReason::NotPermitted
        );
        assert_eq!(
            session_revoke_reason(&WEnum::Unknown(7)),
            SessionRevokeReason::Unknown
        );
    }
}
