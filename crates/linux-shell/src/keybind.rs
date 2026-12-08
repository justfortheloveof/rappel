//! The global keybind: the mapping from the typed combo to protocol bits,
//! and the adapter thread that owns the Wayland connection and the ephemeral
//! `vicinae_hotkey_v1` binding.
//!
//! The mapping layer is pure and headless-tested. The adapter thread is the
//! single owner of the connection: commands arrive over a channel, events are
//! dispatched on this thread, and registration results travel back over
//! channels. The thread survives connection loss with the same backoff the
//! clipboard watcher uses, and re-binds the combo that was live before the
//! loss, so a registration survives a compositor restart within the session.
//!
//! Tests never touch the real socket: the Hyprland gate is injected at the
//! shell, and the live protocol behaviour is verified manually on the target
//! desktop.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use wayland_client::backend::WaylandError;
use wayland_client::protocol::{
    wl_display::{self, WlDisplay},
    wl_registry::{self, WlRegistry},
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

use rappel_core::{Keybind, KeybindKey, KeybindModifiers, KeybindRegistration};

use crate::platform;
use crate::vicinae::vicinae_hotkey_manager_v1::VicinaeHotkeyManagerV1;
use crate::vicinae::vicinae_hotkey_v1::{self, DenyReason, RevokeReason, VicinaeHotkeyV1};
use crate::{ShellError, WakeSignal};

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

/// The protocol wire form of a combo: the unshifted XKB keysym of the trigger
/// key and the modifier bitfield.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Binding {
    pub keysym: u32,
    pub modifiers: u32,
}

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
fn deny_reason_name(reason: &WEnum<DenyReason>) -> String {
    reason_name(reason, |reason| match reason {
        DenyReason::AlreadyBound => "already_bound",
        DenyReason::NotPermitted => "not_permitted",
        DenyReason::Invalid => "invalid",
    })
}

/// Whether the revoke reason is one the protocol file defines. A value it
/// does not define — a future addition — must be treated conservatively as
/// "removed": no auto-rebind.
fn known_revoke_reason(reason: &WEnum<RevokeReason>) -> bool {
    matches!(
        reason,
        WEnum::Value(RevokeReason::Removed | RevokeReason::Superseded | RevokeReason::NotPermitted)
    )
}

/// Names a revoke reason for the ERROR log line.
fn revoke_reason_name(reason: &WEnum<RevokeReason>) -> String {
    reason_name(reason, |reason| match reason {
        RevokeReason::Removed => "removed",
        RevokeReason::Superseded => "superseded",
        RevokeReason::NotPermitted => "not_permitted",
    })
}

/// Commands from the UI to the keybind thread.
enum Command {
    Register {
        binding: Binding,
        reply: SyncSender<KeybindRegistration>,
    },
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

    /// Sends the register request and waits for the compositor's first
    /// answer. The registration result *is* the answer, so the UI thread
    /// blocks here; a thread that died first disconnects the reply channel,
    /// which fails the registration rather than hanging.
    pub(crate) fn register(&mut self, binding: Binding) -> KeybindRegistration {
        let (reply, response) = mpsc::sync_channel(1);
        match self.commands.send(Command::Register { binding, reply }) {
            Ok(()) => response.recv().unwrap_or(KeybindRegistration::Failed),
            Err(_) => KeybindRegistration::Failed,
        }
    }

    /// Takes one press of the active combo, if any.
    pub(crate) fn try_take_press(&self) -> bool {
        take_press(&self.pressed)
    }

    /// Takes one registration result that landed without a UI call waiting
    /// for it — the denial of the one-shot re-request after a revocation.
    pub(crate) fn take_registration(&mut self) -> Option<KeybindRegistration> {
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

/// The per-connection state the event handlers mutate.
struct KeybindState {
    manager: Option<VicinaeHotkeyManagerV1>,
    hotkey: Option<VicinaeHotkeyV1>,
    /// The combo of the current bind request: the re-request target after a
    /// revocation and the re-bind target after a connection loss.
    requested: Option<Binding>,
    /// Some when a bound binding should (re)exist across connections: it is
    /// re-bound once the manager is discovered again after a loss.
    bound: Option<Binding>,
    /// A bind request is awaiting its `bound`/`denied` answer.
    in_flight: bool,
    /// The reply the UI thread blocks on, if a register call is waiting.
    pending: Option<SyncSender<KeybindRegistration>>,
    /// Set by the revoked handler: the loop destroys the revoked object and
    /// re-requests the exact combo once.
    rebind_after_revocation: bool,
    /// Set by the denied handler: the loop destroys the object the protocol
    /// says to destroy, outside this dispatch.
    destroy_hotkey: bool,
    /// Set when the registry delivered the manager global, so the loop can
    /// re-bind the combo that was live before a connection loss.
    manager_just_bound: bool,
    pressed: Arc<AtomicBool>,
    wake: WakeSignal,
    registrations: Sender<KeybindRegistration>,
}

impl KeybindState {
    /// The connection is gone: the binding died with it. Fail any register
    /// request the UI is blocked on and drop everything tied to the dead
    /// connection. `bound` and `requested` survive: the reconnect re-binds
    /// the combo, so a registration that was live before the loss becomes
    /// live again.
    fn on_connection_lost(&mut self) {
        self.fail_pending();
        self.manager = None;
        self.hotkey = None;
        self.in_flight = false;
        self.rebind_after_revocation = false;
        self.destroy_hotkey = false;
        self.manager_just_bound = false;
    }

    /// Unblocks the UI thread waiting on a register reply with a failure.
    fn fail_pending(&mut self) {
        if let Some(reply) = self.pending.take() {
            let _ = reply.send(KeybindRegistration::Failed);
        }
    }

    /// Destroys the current hotkey object, if any. Dropping the proxy alone
    /// is invisible to the compositor: only the protocol's destroy request
    /// releases the object — and with it any combination it holds. The
    /// request is buffered here; the serve loop's flush carries it out
    /// before the requests that follow.
    fn destroy_current_hotkey(&mut self) {
        if let Some(hotkey) = self.hotkey.take() {
            hotkey.destroy();
        }
    }
}

/// Why a serve run ended.
enum ServeOutcome {
    /// A Stop command was processed.
    Stopped,
    /// The connection failed: the error's Display text, logged once here.
    Lost(String),
}

/// The keybind thread: connect, serve, and on loss log once, fail what the UI
/// waits on, and retry with the clipboard watcher's backoff pattern.
fn run(
    commands: Receiver<Command>,
    registrations: Sender<KeybindRegistration>,
    pressed: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    wake: WakeSignal,
) {
    let mut state = KeybindState {
        manager: None,
        hotkey: None,
        requested: None,
        bound: None,
        in_flight: false,
        pending: None,
        rebind_after_revocation: false,
        destroy_hotkey: false,
        manager_just_bound: false,
        pressed,
        wake,
        registrations,
    };
    // A register that arrived before the manager global is held here, not
    // sent. Only one can be outstanding: the UI blocks on each reply.
    let mut deferred: Option<Command> = None;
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
                connection
            }
            Err(error) => {
                if !failure_announced {
                    tracing::error!("global keybind could not connect to the compositor: {error}");
                    failure_announced = true;
                }
                fail_deferred(&mut deferred);
                state.fail_pending();
                if !sleep_backoff(&mut backoff, &stopping) {
                    break;
                }
                continue;
            }
        };

        match serve(&connection, &mut state, &mut deferred, &commands, &stopping) {
            ServeOutcome::Stopped => break,
            ServeOutcome::Lost(error) => {
                if !failure_announced {
                    tracing::error!("global keybind connection lost: {error}");
                    failure_announced = true;
                }
                state.on_connection_lost();
                fail_deferred(&mut deferred);
                if !sleep_backoff(&mut backoff, &stopping) {
                    break;
                }
            }
        }
    }
}

/// Fails a register the UI is blocked on when its connection attempt failed.
fn fail_deferred(deferred: &mut Option<Command>) {
    if let Some(Command::Register { reply, .. }) = deferred.take() {
        let _ = reply.send(KeybindRegistration::Failed);
    }
}

/// Sleeps one backoff step in stoppable slices, doubling it for the next.
fn sleep_backoff(backoff: &mut Duration, stopping: &AtomicBool) -> bool {
    let delay = *backoff;
    *backoff = (*backoff * 2).min(platform::MAX_BACKOFF);
    platform::sleep_unless_stopped(delay, stopping)
}

/// Serves one connection: dispatch events, act on what they left, process
/// commands, and read the socket without blocking beyond the command poll.
fn serve(
    connection: &Connection,
    state: &mut KeybindState,
    deferred: &mut Option<Command>,
    commands: &Receiver<Command>,
    stopping: &AtomicBool,
) -> ServeOutcome {
    let mut queue = connection.new_event_queue::<KeybindState>();
    let qh = queue.handle();
    let _display = connection.display();
    _display.get_registry(&qh, ());

    loop {
        // The shutdown flag outranks everything: a deferred register must
        // never hold the join hostage while the manager is still missing.
        if stopping.load(Ordering::Acquire) {
            return ServeOutcome::Stopped;
        }

        if let Err(error) = queue.dispatch_pending(state) {
            return ServeOutcome::Lost(error.to_string());
        }
        act_on_state(state, &qh);

        let command = match deferred.take() {
            Some(command) => Some(command),
            None => commands.recv_timeout(COMMAND_POLL).ok(),
        };
        match command {
            Some(Command::Stop) => return ServeOutcome::Stopped,
            Some(Command::Register { binding, reply }) => {
                if state.manager.is_none() {
                    *deferred = Some(Command::Register { binding, reply });
                } else {
                    apply_register(state, &qh, binding, reply);
                }
            }
            None => {}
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

/// The work an event dispatch left for the loop: destroy the object a
/// denial said to destroy, run the one-shot re-request a revocation asked
/// for, and re-bind the combo that was live before a loss once the manager
/// is discovered again.
fn act_on_state(state: &mut KeybindState, qh: &QueueHandle<KeybindState>) {
    if state.destroy_hotkey {
        state.destroy_current_hotkey();
        state.destroy_hotkey = false;
    }

    if state.rebind_after_revocation {
        state.rebind_after_revocation = false;
        // Reconfiguring is destroying and binding again: the revoked object
        // is destroyed so the combination is released, then the combo is
        // re-bound. The outcome resolves through the normal bound/denied
        // handlers.
        state.destroy_current_hotkey();
        if let Some(binding) = state.requested {
            issue_bind(state, qh, binding);
        }
    }

    if state.manager_just_bound {
        state.manager_just_bound = false;
        if state.manager.is_some()
            && state.hotkey.is_none()
            && !state.in_flight
            && let Some(binding) = state.bound
        {
            issue_bind(state, qh, binding);
        }
    }
}

/// A register request from the UI: destroy the previous binding —
/// reconfiguring is destroying and binding again — then bind the new combo
/// and hold the reply until the compositor's first answer.
fn apply_register(
    state: &mut KeybindState,
    qh: &QueueHandle<KeybindState>,
    binding: Binding,
    reply: SyncSender<KeybindRegistration>,
) {
    state.destroy_current_hotkey();
    state.bound = None;
    state.requested = Some(binding);
    state.pending = Some(reply);
    state.rebind_after_revocation = false;
    state.destroy_hotkey = false;
    issue_bind(state, qh, binding);
}

/// Sends one bind request. The seat is null — the binding covers every seat
/// of the client, which is what most clients pass — and the app_id and
/// description are advisory strings the compositor may show.
fn issue_bind(state: &mut KeybindState, qh: &QueueHandle<KeybindState>, binding: Binding) {
    let Some(manager) = state.manager.as_ref() else {
        return;
    };
    let hotkey = manager.bind(
        binding.keysym,
        binding.modifiers,
        None,
        APP_ID.to_owned(),
        DESCRIPTION.to_owned(),
        qh,
        (),
    );
    state.hotkey = Some(hotkey);
    state.in_flight = true;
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
            state.manager_just_bound = true;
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

impl Dispatch<VicinaeHotkeyV1, ()> for KeybindState {
    fn event(
        state: &mut Self,
        _proxy: &VicinaeHotkeyV1,
        event: vicinae_hotkey_v1::Event,
        _data: &(),
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        use vicinae_hotkey_v1::Event;
        match event {
            Event::Bound => {
                state.bound = state.requested;
                state.in_flight = false;
                // Only a waiting UI call hears about success; an async
                // re-bind that succeeds changes nothing the UI must know.
                if let Some(reply) = state.pending.take() {
                    let _ = reply.send(KeybindRegistration::Registered);
                }
            }
            Event::Denied { reason, message } => {
                // The ERROR carries Hyprland's message, which names the
                // conflicting bind and exists nowhere else.
                tracing::error!(
                    "global keybind denied ({}): {message}",
                    deny_reason_name(&reason)
                );
                // The protocol: destroy the object after a denial; the loop
                // does it outside this dispatch.
                state.destroy_hotkey = true;
                state.bound = None;
                state.in_flight = false;
                match state.pending.take() {
                    Some(reply) => {
                        let _ = reply.send(KeybindRegistration::Failed);
                    }
                    // A denial that lands without a waiting call — the
                    // one-shot re-request after a revocation — travels over
                    // the drain channel the frame loop takes from.
                    None => {
                        let _ = state.registrations.send(KeybindRegistration::Failed);
                    }
                }
            }
            Event::Revoked { reason, message } => {
                tracing::error!(
                    "global keybind revoked ({}): {message}",
                    revoke_reason_name(&reason)
                );
                if known_revoke_reason(&reason) {
                    // One immediate re-request of the exact combo, whatever
                    // the reason; a denied re-request then reports Failed.
                    if state.bound.is_some() {
                        state.rebind_after_revocation = true;
                    }
                } else {
                    // A reason the protocol file does not define: treat it
                    // conservatively as "removed" — no auto-rebind.
                    state.bound = None;
                }
            }
            Event::Pressed { serial: _, time: _ } => {
                // The serial is an xdg-activation serial the app never
                // spends; only the activation itself matters.
                state.pressed.store(true, Ordering::Release);
                (state.wake)();
            }
            Event::Released { serial: _, time: _ } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use wayland_client::WEnum;

    use std::sync::atomic::AtomicBool;

    use rappel_core::{Keybind, KeybindKey, KeybindModifiers};

    use super::{
        Binding, binding_for, deny_reason_name, known_revoke_reason, revoke_reason_name, take_press,
    };
    use crate::vicinae::vicinae_hotkey_v1::{DenyReason, RevokeReason};

    fn combo(key: KeybindKey, modifiers: KeybindModifiers) -> Keybind {
        Keybind::new(modifiers, key)
    }

    fn none() -> KeybindModifiers {
        KeybindModifiers::default()
    }

    #[test]
    fn the_default_combo_maps_to_alt_plus_the_grave_keysym() {
        let binding = binding_for(&Keybind::default());
        assert_eq!(
            binding,
            Binding {
                keysym: 0x60,
                modifiers: 4,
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

        assert!(known_revoke_reason(&WEnum::Value(
            RevokeReason::try_from(0).expect("removed")
        )));
        assert!(known_revoke_reason(&WEnum::Value(
            RevokeReason::try_from(1).expect("superseded")
        )));
        assert!(!known_revoke_reason(&WEnum::Unknown(7)));
        assert_eq!(revoke_reason_name(&WEnum::Unknown(7)), "unknown (7)");
    }
}
