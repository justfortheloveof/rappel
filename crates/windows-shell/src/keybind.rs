//! Windows global-hotkey adapter: one registered combo, polled on the UI thread.

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use rappel_core::{Keybind, KeybindKey, KeybindRegistration};

use crate::keybind_registrations::KeybindRegistrationQueue;

/// The manager operations the adapter needs from the OS hotkey backend.
pub(crate) trait HotkeyPort: Sized {
    /// Creates the backend, if this environment supports one.
    fn create() -> Option<Self>;
    /// Registers `combo`, reporting whether the OS accepted it.
    fn register(&mut self, combo: HotKey) -> bool;
    /// Unregisters `combo`, ignoring any error.
    fn unregister(&self, combo: HotKey);
}

impl HotkeyPort for GlobalHotKeyManager {
    fn create() -> Option<Self> {
        GlobalHotKeyManager::new().ok()
    }

    fn register(&mut self, combo: HotKey) -> bool {
        GlobalHotKeyManager::register(self, combo).is_ok()
    }

    fn unregister(&self, combo: HotKey) {
        let _ = GlobalHotKeyManager::unregister(self, combo);
    }
}

/// The OS binding for a single global shortcut.
///
/// `global-hotkey` needs a win32 event loop on the thread that creates the
/// manager, so this value must be created and polled on the UI thread. A
/// [`KeybindRegistration::Registered`] result only reports the OS call; it does
/// not promise that a keystroke will arrive.
pub(crate) struct KeybindAdapter<M: HotkeyPort = GlobalHotKeyManager> {
    manager: M,
    registered: Option<HotKey>,
    pending_registrations: KeybindRegistrationQueue,
}

impl<M: HotkeyPort> KeybindAdapter<M> {
    /// Creates the manager on the calling thread and queues the initial
    /// registration outcome for the drain.
    ///
    /// A failure to create the manager returns `None` so the shell can queue a
    /// failed outcome, and leaves no adapter so a later rebind can try again.
    /// The saved combo is never changed here.
    pub(crate) fn start(saved: &Keybind) -> Option<Self> {
        Some(Self::with_manager(M::create()?, saved))
    }

    fn with_manager(manager: M, saved: &Keybind) -> Self {
        let mut adapter = Self {
            manager,
            registered: None,
            pending_registrations: KeybindRegistrationQueue::new(),
        };
        let registration = adapter.register(saved);
        adapter.pending_registrations.push(registration);
        adapter
    }

    /// Unregisters the active combo before registering `current` immediately,
    /// queueing the outcome for the drain.
    ///
    /// The combo we actually bound is authoritative: caller-supplied state can
    /// diverge after a failed launch, and two live bindings must be impossible.
    /// `previous` is the fallback when nothing is bound. Unregister errors are
    /// ignored, and there is no availability probe, denylist or alternative
    /// combo to try if the OS rejects `current`.
    pub(crate) fn rebind(&mut self, previous: &Keybind, current: &Keybind) {
        match self.registered.take() {
            Some(bound) => self.unregister(bound),
            None => self.unregister(hotkey(previous)),
        }
        let registration = self.register(current);
        self.pending_registrations.push(registration);
    }

    fn unregister(&self, combo: HotKey) {
        self.manager.unregister(combo);
    }

    /// Takes one queued synchronous registration outcome, if any.
    pub(crate) fn try_take_keybind_registration(&mut self) -> Option<KeybindRegistration> {
        self.pending_registrations.try_take()
    }

    /// Takes one press of the active combo, ignoring releases and stale ids.
    pub(crate) fn try_take_keybind(&self) -> bool {
        let active = self.registered.map(|keybind| keybind.id());
        while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
            if event.state() == HotKeyState::Pressed && Some(event.id()) == active {
                return true;
            }
        }
        false
    }

    fn register(&mut self, combo: &Keybind) -> KeybindRegistration {
        let keybind = hotkey(combo);
        if self.manager.register(keybind) {
            self.registered = Some(keybind);
            KeybindRegistration::Registered
        } else {
            KeybindRegistration::Failed
        }
    }
}

impl<M: HotkeyPort> Drop for KeybindAdapter<M> {
    fn drop(&mut self) {
        if let Some(combo) = self.registered.take() {
            self.manager.unregister(combo);
        }
    }
}

/// The `global-hotkey` binding for a combo; the typed value always maps.
fn hotkey(keybind: &Keybind) -> HotKey {
    let modifiers = keybind.modifiers();
    let mut mods = Modifiers::empty();
    if modifiers.ctrl {
        mods.insert(Modifiers::CONTROL);
    }
    if modifiers.alt {
        mods.insert(Modifiers::ALT);
    }
    if modifiers.shift {
        mods.insert(Modifiers::SHIFT);
    }
    if modifiers.win {
        mods.insert(Modifiers::META);
    }
    HotKey::new(Some(mods), code(keybind.key()))
}

/// The win32 key code for a key; the set is the OS's own key set.
fn code(key: KeybindKey) -> Code {
    match key {
        KeybindKey::KeyA => Code::KeyA,
        KeybindKey::KeyB => Code::KeyB,
        KeybindKey::KeyC => Code::KeyC,
        KeybindKey::KeyD => Code::KeyD,
        KeybindKey::KeyE => Code::KeyE,
        KeybindKey::KeyF => Code::KeyF,
        KeybindKey::KeyG => Code::KeyG,
        KeybindKey::KeyH => Code::KeyH,
        KeybindKey::KeyI => Code::KeyI,
        KeybindKey::KeyJ => Code::KeyJ,
        KeybindKey::KeyK => Code::KeyK,
        KeybindKey::KeyL => Code::KeyL,
        KeybindKey::KeyM => Code::KeyM,
        KeybindKey::KeyN => Code::KeyN,
        KeybindKey::KeyO => Code::KeyO,
        KeybindKey::KeyP => Code::KeyP,
        KeybindKey::KeyQ => Code::KeyQ,
        KeybindKey::KeyR => Code::KeyR,
        KeybindKey::KeyS => Code::KeyS,
        KeybindKey::KeyT => Code::KeyT,
        KeybindKey::KeyU => Code::KeyU,
        KeybindKey::KeyV => Code::KeyV,
        KeybindKey::KeyW => Code::KeyW,
        KeybindKey::KeyX => Code::KeyX,
        KeybindKey::KeyY => Code::KeyY,
        KeybindKey::KeyZ => Code::KeyZ,
        KeybindKey::Digit0 => Code::Digit0,
        KeybindKey::Digit1 => Code::Digit1,
        KeybindKey::Digit2 => Code::Digit2,
        KeybindKey::Digit3 => Code::Digit3,
        KeybindKey::Digit4 => Code::Digit4,
        KeybindKey::Digit5 => Code::Digit5,
        KeybindKey::Digit6 => Code::Digit6,
        KeybindKey::Digit7 => Code::Digit7,
        KeybindKey::Digit8 => Code::Digit8,
        KeybindKey::Digit9 => Code::Digit9,
        KeybindKey::F1 => Code::F1,
        KeybindKey::F2 => Code::F2,
        KeybindKey::F3 => Code::F3,
        KeybindKey::F4 => Code::F4,
        KeybindKey::F5 => Code::F5,
        KeybindKey::F6 => Code::F6,
        KeybindKey::F7 => Code::F7,
        KeybindKey::F8 => Code::F8,
        KeybindKey::F9 => Code::F9,
        KeybindKey::F10 => Code::F10,
        KeybindKey::F11 => Code::F11,
        KeybindKey::F12 => Code::F12,
        KeybindKey::F13 => Code::F13,
        KeybindKey::F14 => Code::F14,
        KeybindKey::F15 => Code::F15,
        KeybindKey::F16 => Code::F16,
        KeybindKey::F17 => Code::F17,
        KeybindKey::F18 => Code::F18,
        KeybindKey::F19 => Code::F19,
        KeybindKey::F20 => Code::F20,
        KeybindKey::F21 => Code::F21,
        KeybindKey::F22 => Code::F22,
        KeybindKey::F23 => Code::F23,
        KeybindKey::F24 => Code::F24,
        KeybindKey::ArrowUp => Code::ArrowUp,
        KeybindKey::ArrowDown => Code::ArrowDown,
        KeybindKey::ArrowLeft => Code::ArrowLeft,
        KeybindKey::ArrowRight => Code::ArrowRight,
        KeybindKey::Backquote => Code::Backquote,
        KeybindKey::Minus => Code::Minus,
        KeybindKey::Equal => Code::Equal,
        KeybindKey::BracketLeft => Code::BracketLeft,
        KeybindKey::BracketRight => Code::BracketRight,
        KeybindKey::Backslash => Code::Backslash,
        KeybindKey::Semicolon => Code::Semicolon,
        KeybindKey::Quote => Code::Quote,
        KeybindKey::Comma => Code::Comma,
        KeybindKey::Period => Code::Period,
        KeybindKey::Slash => Code::Slash,
        KeybindKey::IntlBackslash => Code::IntlBackslash,
        KeybindKey::Space => Code::Space,
        KeybindKey::Tab => Code::Tab,
        KeybindKey::Enter => Code::Enter,
        KeybindKey::Backspace => Code::Backspace,
        KeybindKey::Insert => Code::Insert,
        KeybindKey::Delete => Code::Delete,
        KeybindKey::Home => Code::Home,
        KeybindKey::End => Code::End,
        KeybindKey::PageUp => Code::PageUp,
        KeybindKey::PageDown => Code::PageDown,
        KeybindKey::CapsLock => Code::CapsLock,
        KeybindKey::NumLock => Code::NumLock,
        KeybindKey::ScrollLock => Code::ScrollLock,
        KeybindKey::PrintScreen => Code::PrintScreen,
        KeybindKey::Pause => Code::Pause,
        KeybindKey::ContextMenu => Code::ContextMenu,
        KeybindKey::NumpadAdd => Code::NumpadAdd,
        KeybindKey::BrowserBack => Code::BrowserBack,
        KeybindKey::BrowserForward => Code::BrowserForward,
        KeybindKey::BrowserRefresh => Code::BrowserRefresh,
        KeybindKey::BrowserSearch => Code::BrowserSearch,
        KeybindKey::BrowserHome => Code::BrowserHome,
        KeybindKey::BrowserFavorites => Code::BrowserFavorites,
        KeybindKey::BrowserStop => Code::BrowserStop,
        KeybindKey::MediaPlayPause => Code::MediaPlayPause,
        KeybindKey::MediaTrackNext => Code::MediaTrackNext,
        KeybindKey::MediaTrackPrevious => Code::MediaTrackPrevious,
        KeybindKey::MediaStop => Code::MediaStop,
        KeybindKey::AudioVolumeMute => Code::AudioVolumeMute,
        KeybindKey::AudioVolumeDown => Code::AudioVolumeDown,
        KeybindKey::AudioVolumeUp => Code::AudioVolumeUp,
        KeybindKey::LaunchMail => Code::LaunchMail,
        KeybindKey::LaunchApp1 => Code::LaunchApp1,
        KeybindKey::LaunchApp2 => Code::LaunchApp2,
        KeybindKey::Help => Code::Help,
        KeybindKey::Sleep => Code::Sleep,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    use global_hotkey::hotkey::HotKey;
    use rappel_core::{Keybind, KeybindKey, KeybindModifiers, KeybindRegistration};

    use super::{HotkeyPort, KeybindAdapter, hotkey};

    #[derive(Default)]
    struct FakeState {
        register_results: VecDeque<bool>,
        unregistered: Vec<HotKey>,
    }

    #[derive(Clone, Default)]
    struct FakeHotkeys(Rc<RefCell<FakeState>>);

    impl FakeHotkeys {
        fn with_results(results: impl IntoIterator<Item = bool>) -> Self {
            let mut state = FakeState::default();
            state.register_results.extend(results);
            Self(Rc::new(RefCell::new(state)))
        }

        fn unregistered(&self) -> Vec<HotKey> {
            self.0.borrow().unregistered.clone()
        }
    }

    impl HotkeyPort for FakeHotkeys {
        fn create() -> Option<Self> {
            Some(Self::default())
        }

        fn register(&mut self, _combo: HotKey) -> bool {
            self.0
                .borrow_mut()
                .register_results
                .pop_front()
                .unwrap_or(true)
        }

        fn unregister(&self, combo: HotKey) {
            self.0.borrow_mut().unregistered.push(combo);
        }
    }

    fn key(code: KeybindKey) -> Keybind {
        Keybind::new(KeybindModifiers::default(), code)
    }

    fn key_a() -> Keybind {
        key(KeybindKey::KeyA)
    }

    fn key_b() -> Keybind {
        key(KeybindKey::KeyB)
    }

    fn key_c() -> Keybind {
        key(KeybindKey::KeyC)
    }

    fn key_p() -> Keybind {
        key(KeybindKey::KeyP)
    }

    #[test]
    fn with_manager_queues_the_initial_registration_and_draining_empties_it() {
        let fake = FakeHotkeys::with_results([true]);
        let mut adapter = KeybindAdapter::with_manager(fake.clone(), &key_a());

        assert_eq!(
            adapter.try_take_keybind_registration(),
            Some(KeybindRegistration::Registered)
        );
        assert_eq!(adapter.try_take_keybind_registration(), None);
    }

    #[test]
    fn start_creates_an_adapter_that_drains_one_initial_outcome() {
        let mut adapter = KeybindAdapter::<FakeHotkeys>::start(&key_a())
            .expect("a created manager yields an adapter");

        assert_eq!(
            adapter.try_take_keybind_registration(),
            Some(KeybindRegistration::Registered)
        );
        assert_eq!(adapter.try_take_keybind_registration(), None);
    }

    #[test]
    fn rebind_unregisters_the_bound_combo_and_queues_outcomes_in_attempt_order() {
        let fake = FakeHotkeys::with_results([true, true, false]);
        let mut adapter = KeybindAdapter::with_manager(fake.clone(), &key_a());
        assert_eq!(
            adapter.try_take_keybind_registration(),
            Some(KeybindRegistration::Registered)
        );

        adapter.rebind(&key_a(), &key_b());
        adapter.rebind(&key_b(), &key_c());

        assert_eq!(
            fake.unregistered(),
            vec![hotkey(&key_a()), hotkey(&key_b())]
        );
        assert_eq!(
            adapter.try_take_keybind_registration(),
            Some(KeybindRegistration::Registered)
        );
        assert_eq!(
            adapter.try_take_keybind_registration(),
            Some(KeybindRegistration::Failed)
        );
        assert_eq!(adapter.try_take_keybind_registration(), None);
    }

    #[test]
    fn a_failed_registration_does_not_mark_the_combo_active() {
        let fake = FakeHotkeys::with_results([true, false, true]);
        let mut adapter = KeybindAdapter::with_manager(fake.clone(), &key_a());
        assert_eq!(
            adapter.try_take_keybind_registration(),
            Some(KeybindRegistration::Registered)
        );

        adapter.rebind(&key_a(), &key_b());
        assert_eq!(
            adapter.try_take_keybind_registration(),
            Some(KeybindRegistration::Failed)
        );
        adapter.rebind(&key_p(), &key_c());

        assert_eq!(
            fake.unregistered(),
            vec![hotkey(&key_a()), hotkey(&key_p())]
        );
        assert_eq!(
            adapter.try_take_keybind_registration(),
            Some(KeybindRegistration::Registered)
        );
    }

    #[test]
    fn dropping_the_adapter_unregisters_the_active_combo() {
        let fake = FakeHotkeys::with_results([true]);
        let adapter = KeybindAdapter::with_manager(fake.clone(), &key_a());

        drop(adapter);

        assert_eq!(fake.unregistered(), vec![hotkey(&key_a())]);
    }

    #[test]
    fn try_take_keybind_is_false_without_a_press_event() {
        let fake = FakeHotkeys::with_results([true]);
        let adapter = KeybindAdapter::with_manager(fake, &key_a());

        assert!(!adapter.try_take_keybind());
    }
}
