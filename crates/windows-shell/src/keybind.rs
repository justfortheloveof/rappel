//! Windows global-hotkey adapter: one registered combo, polled on the UI thread.

use std::str::FromStr;

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use rappel_core::{Keybind, KeybindRegistration};

/// The OS binding for a single global shortcut.
///
/// `global-hotkey` needs a win32 event loop on the thread that creates the
/// manager, so this value must be created and polled on the UI thread. A
/// [`KeybindRegistration::Registered`] result only reports the OS call; it does
/// not promise that a keystroke will arrive.
pub(crate) struct KeybindAdapter {
    manager: GlobalHotKeyManager,
    registered: Option<HotKey>,
}

impl KeybindAdapter {
    /// Creates the manager on the calling thread and registers `saved`.
    ///
    /// A failure to create the manager yields no adapter, so a later rebind
    /// can try again. The saved combo is never changed here.
    pub(crate) fn start(saved: &Keybind) -> (Option<Self>, KeybindRegistration) {
        match GlobalHotKeyManager::new() {
            Ok(manager) => {
                let mut adapter = Self {
                    manager,
                    registered: None,
                };
                let registration = adapter.register(saved);
                (Some(adapter), registration)
            }
            Err(error) => (None, failure(error)),
        }
    }

    /// Unregisters the active combo before registering `current` immediately.
    ///
    /// The combo we actually bound is authoritative: caller-supplied state can
    /// diverge after a failed launch, and two live bindings must be impossible.
    /// `previous` is the fallback when nothing is bound. Unregister errors are
    /// ignored, and there is no availability probe, denylist or alternative
    /// combo to try if the OS rejects `current`.
    pub(crate) fn rebind(&mut self, previous: &Keybind, current: &Keybind) -> KeybindRegistration {
        match self.registered.take() {
            Some(bound) => self.unregister(bound),
            None => self.unregister_text(previous),
        }
        self.register(current)
    }

    fn unregister(&self, combo: HotKey) {
        let _ = self.manager.unregister(combo);
    }

    fn unregister_text(&self, combo: &Keybind) {
        if let Ok(combo) = HotKey::from_str(combo.as_str()) {
            self.unregister(combo);
        }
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
        let keybind = match HotKey::from_str(combo.as_str()) {
            Ok(keybind) => keybind,
            Err(_) => return KeybindRegistration::Failed,
        };
        match self.manager.register(keybind) {
            Ok(()) => {
                self.registered = Some(keybind);
                KeybindRegistration::Registered
            }
            Err(error) => failure(error),
        }
    }
}

impl Drop for KeybindAdapter {
    fn drop(&mut self) {
        if let Some(combo) = self.registered.take() {
            self.unregister(combo);
        }
    }
}

/// Every library error is a failed registration; Win32 1409 is one of them.
fn failure(error: global_hotkey::Error) -> KeybindRegistration {
    match error {
        global_hotkey::Error::AlreadyRegistered(_) => KeybindRegistration::Failed,
        // `Error` is non-exhaustive: future failures fail the same way.
        _ => KeybindRegistration::Failed,
    }
}
