use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use eframe::egui::{Event, WindowLevel, pos2, vec2};
use raw_window_handle::{AppKitWindowHandle, HandleError, RawWindowHandle, Win32WindowHandle};

use super::paths::DIAGNOSTICS_FILE;
use super::{
    CloakPurpose, CloakedRoot, PendingFocus, REVEAL_FALLBACK_PASSES, TRANSPARENT_CLEAR_COLOR,
    WindowExposure, cancel_picker_cloak, configure_splash_window, focus_lost, install_panic_hook,
    open_diagnostics_subscriber, picker_clear_color, placement_landed, repaint_delay,
    restore_picker_shadow_once, scheduled_repaint_delay, should_arm_picker_cloak, splash_viewport,
};

#[test]
fn windows_splash_viewport_is_transparent_frameless_and_non_activating_at_splash_size() {
    let viewport = splash_viewport();

    assert_eq!(viewport.title.as_deref(), Some("Rappel"));
    assert_eq!(viewport.decorations, Some(false));
    assert_eq!(viewport.taskbar, Some(false));
    assert_eq!(viewport.transparent, Some(true));
    assert_eq!(viewport.inner_size, Some(vec2(350.0, 184.0)));
    assert_eq!(viewport.active, Some(false));
    assert_eq!(viewport.window_level, Some(WindowLevel::AlwaysOnTop));
    assert_eq!(viewport.min_inner_size, None);
    assert_eq!(viewport.mouse_passthrough, None);
}

#[test]
fn splash_window_setup_orders_shadow_transparency_transitions_and_cloak() {
    use std::cell::RefCell;
    use std::num::NonZeroIsize;

    let hwnd = NonZeroIsize::new(0x1234).expect("non-zero handle");
    let events = RefCell::new(Vec::new());

    let cloaked = configure_splash_window(
        Ok(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))),
        || events.borrow_mut().push("shadow"),
        |received| {
            events.borrow_mut().push(if received == hwnd.get() {
                "transparency"
            } else {
                "unexpected handle"
            });
            Ok(())
        },
        |received| {
            events.borrow_mut().push(if received == hwnd.get() {
                "disable transitions"
            } else {
                "unexpected handle"
            });
            Ok(())
        },
        |received| {
            events.borrow_mut().push(if received == hwnd.get() {
                "cloak"
            } else {
                "unexpected handle"
            });
            Ok(())
        },
    );

    assert_eq!(
        *events.borrow(),
        ["shadow", "transparency", "disable transitions", "cloak"]
    );
    assert_eq!(cloaked, Some(hwnd.get()));
}

#[test]
fn splash_window_setup_returns_no_handle_when_cloaking_fails() {
    use std::num::NonZeroIsize;

    let hwnd = NonZeroIsize::new(0x1234).expect("non-zero handle");
    let cloaked = configure_splash_window(
        Ok(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))),
        || {},
        |_| Ok(()),
        |_| Ok(()),
        |_| Err(-1),
    );

    assert_eq!(cloaked, None);
}

#[test]
fn splash_window_setup_logs_one_error_when_disabling_transitions_fails_and_still_cloaks() {
    use std::cell::Cell;
    use std::num::NonZeroIsize;

    const E_FAIL: i32 = -2147467259;

    let dir = TempDir::new("splash-transition-failure");
    let (file, subscriber) = diagnostics_writer(&dir);
    let hwnd = NonZeroIsize::new(0x1234).expect("non-zero handle");
    let cloak_called = Cell::new(false);

    let cloaked = tracing::subscriber::with_default(subscriber, || {
        configure_splash_window(
            Ok(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))),
            || {},
            |_| Ok(()),
            |_| Err(E_FAIL),
            |_| {
                cloak_called.set(true);
                Ok(())
            },
        )
    });

    assert!(cloak_called.get());
    assert_eq!(cloaked, Some(hwnd.get()));
    let text = fs::read_to_string(&file).unwrap();
    let errors: Vec<_> = text.lines().filter(|line| line.contains("ERROR")).collect();
    assert_eq!(errors.len(), 1, "{text}");
    assert!(
        errors[0].contains("could not disable window transitions: HRESULT 0x80004005"),
        "{text}"
    );
}

#[test]
fn splash_window_setup_skips_dwm_without_a_win32_handle() {
    use std::cell::Cell;
    use std::ptr::NonNull;

    for handle in [
        Ok(RawWindowHandle::AppKit(AppKitWindowHandle::new(
            NonNull::dangling(),
        ))),
        Err(HandleError::NotSupported),
    ] {
        let shadow_disabled = Cell::new(false);
        let transparency_called = Cell::new(false);
        let transitions_disabled = Cell::new(false);
        let cloak_called = Cell::new(false);

        let cloaked = configure_splash_window(
            handle,
            || shadow_disabled.set(true),
            |_| {
                transparency_called.set(true);
                Ok(())
            },
            |_| {
                transitions_disabled.set(true);
                Ok(())
            },
            |_| {
                cloak_called.set(true);
                Ok(())
            },
        );

        assert!(shadow_disabled.get());
        assert!(!transparency_called.get());
        assert!(!transitions_disabled.get());
        assert!(!cloak_called.get());
        assert_eq!(cloaked, None);
    }
}

#[test]
fn picker_shadow_restore_is_skipped_when_not_requested() {
    let mut toggles = 0;

    restore_picker_shadow_once(false, Some(&()), |_| toggles += 1);

    assert_eq!(toggles, 0);
}

#[test]
fn picker_shadow_restore_enables_shadow_once_when_requested_with_a_window() {
    let mut toggles = 0;

    restore_picker_shadow_once(true, Some(&()), |_| toggles += 1);

    assert_eq!(toggles, 1);
}

#[test]
fn picker_shadow_restore_without_a_window_logs_one_error_and_continues() {
    let dir = TempDir::new("shadow-restore-missing-window");
    let (file, subscriber) = diagnostics_writer(&dir);
    let mut toggles = 0;

    tracing::subscriber::with_default(subscriber, || {
        restore_picker_shadow_once::<()>(true, None, |_| toggles += 1);
    });

    assert_eq!(toggles, 0);
    let text = fs::read_to_string(&file).unwrap();
    let errors: Vec<_> = text.lines().filter(|line| line.contains("ERROR")).collect();
    assert_eq!(errors.len(), 1, "{text}");
    assert!(
        errors[0].contains("could not restore picker window shadow: root window unavailable"),
        "{text}"
    );
}

#[test]
fn cloaked_splash_waits_through_the_first_logic_pass() {
    let mut splash = CloakedRoot::new(0x1234, CloakPurpose::Splash);

    assert_eq!(splash.poll(None, None), None);
}

#[test]
fn cloaked_splash_reveals_on_the_next_pass_without_a_pending_placement() {
    let mut splash = CloakedRoot::new(0x1234, CloakPurpose::Splash);

    assert_eq!(splash.poll(None, None), None);
    assert_eq!(splash.poll(None, None), Some(0x1234));
}

#[test]
fn cloaked_splash_waits_for_the_requested_placement_to_land() {
    let mut splash = CloakedRoot::new(0x1234, CloakPurpose::Splash);
    let target = pos2(300.0, 260.0);
    let elsewhere = Some(eframe::egui::Rect::from_min_size(
        pos2(0.0, 0.0),
        vec2(350.0, 184.0),
    ));
    let landed = eframe::egui::Rect::from_min_size(target, vec2(350.0, 184.0));

    assert_eq!(splash.poll(Some(target), elsewhere), None);
    assert_eq!(splash.poll(Some(target), Some(landed)), Some(0x1234));
}

#[test]
fn cloaked_splash_reveals_after_the_fallback_when_placement_never_lands() {
    let mut splash = CloakedRoot::new(0x1234, CloakPurpose::Splash);
    let target = pos2(300.0, 260.0);
    let elsewhere = Some(eframe::egui::Rect::from_min_size(
        pos2(0.0, 0.0),
        vec2(350.0, 184.0),
    ));

    assert_eq!(splash.poll(Some(target), elsewhere), None);
    for _ in 2..REVEAL_FALLBACK_PASSES {
        assert_eq!(splash.poll(Some(target), elsewhere), None);
    }
    assert_eq!(splash.poll(Some(target), elsewhere), Some(0x1234));
}

#[test]
fn cloaked_picker_waits_through_the_first_logic_pass_then_reveals_without_a_target() {
    let mut picker = CloakedRoot::new(0x5678, CloakPurpose::Picker);

    assert_eq!(picker.poll(None, None), None);
    assert_eq!(picker.poll(None, None), Some(0x5678));
}

#[test]
fn cloaked_picker_waits_for_the_requested_placement_to_land() {
    let mut picker = CloakedRoot::new(0x5678, CloakPurpose::Picker);
    let target = pos2(300.0, 260.0);
    let elsewhere = Some(eframe::egui::Rect::from_min_size(
        pos2(0.0, 0.0),
        vec2(350.0, 184.0),
    ));
    let landed = eframe::egui::Rect::from_min_size(target, vec2(350.0, 184.0));

    assert_eq!(picker.poll(Some(target), elsewhere), None);
    assert_eq!(picker.poll(Some(target), elsewhere), None);
    assert_eq!(picker.poll(Some(target), Some(landed)), Some(0x5678));
}

#[test]
fn cloaked_picker_waits_through_the_first_logic_pass_even_when_already_landed() {
    let mut picker = CloakedRoot::new(0x5678, CloakPurpose::Picker);
    let target = pos2(300.0, 260.0);
    let landed = eframe::egui::Rect::from_min_size(target, vec2(350.0, 184.0));

    assert_eq!(picker.poll(Some(target), Some(landed)), None);
    assert_eq!(picker.poll(Some(target), Some(landed)), Some(0x5678));
}

#[test]
fn cloaked_picker_reveals_after_the_fallback_when_placement_never_lands() {
    let mut picker = CloakedRoot::new(0x5678, CloakPurpose::Picker);
    let target = pos2(300.0, 260.0);
    let elsewhere = Some(eframe::egui::Rect::from_min_size(
        pos2(0.0, 0.0),
        vec2(350.0, 184.0),
    ));

    assert_eq!(picker.poll(Some(target), elsewhere), None);
    for _ in 2..REVEAL_FALLBACK_PASSES {
        assert_eq!(picker.poll(Some(target), elsewhere), None);
    }
    assert_eq!(picker.poll(Some(target), elsewhere), Some(0x5678));
}

#[test]
fn cancel_picker_cloak_clears_a_pending_picker_and_returns_its_handle() {
    let mut pending = Some(CloakedRoot::new(0x5678, CloakPurpose::Picker));

    assert_eq!(cancel_picker_cloak(&mut pending), Some(0x5678));
    assert!(pending.is_none());
}

#[test]
fn cancel_picker_cloak_leaves_a_pending_splash_untouched() {
    let mut pending = Some(CloakedRoot::new(0x1234, CloakPurpose::Splash));

    assert_eq!(cancel_picker_cloak(&mut pending), None);
    assert_eq!(pending.as_ref().map(|cloak| cloak.hwnd), Some(0x1234));
}

#[test]
fn cancel_picker_cloak_returns_none_and_leaves_an_empty_slot_empty() {
    let mut pending = None;

    assert_eq!(cancel_picker_cloak(&mut pending), None);
    assert!(pending.is_none());
}

#[test]
fn rearming_a_picker_cloak_resets_passes_failures_and_uses_the_current_target() {
    let mut pending = Some(CloakedRoot::new(0x5678, CloakPurpose::Picker));
    let stale = pending.as_mut().expect("pending picker cloak");
    assert_eq!(stale.poll(None, None), None);
    assert!(!stale.record_uncloak_failure());
    assert!(!stale.record_uncloak_failure());
    assert_eq!(cancel_picker_cloak(&mut pending), Some(0x5678));

    let target = pos2(300.0, 260.0);
    let elsewhere = Some(eframe::egui::Rect::from_min_size(
        pos2(0.0, 0.0),
        vec2(350.0, 184.0),
    ));
    let landed = eframe::egui::Rect::from_min_size(target, vec2(350.0, 184.0));
    pending = Some(CloakedRoot::new(0x9abc, CloakPurpose::Picker));
    let fresh = pending.as_mut().expect("fresh picker cloak");

    assert_eq!(fresh.poll(Some(target), elsewhere), None);
    assert_eq!(fresh.poll(Some(target), elsewhere), None);
    assert_eq!(fresh.poll(Some(target), Some(landed)), Some(0x9abc));
    assert!(!fresh.record_uncloak_failure());
    assert!(!fresh.record_uncloak_failure());
    assert!(fresh.record_uncloak_failure());
}

#[test]
fn picker_uncloak_failure_retries_on_the_next_logic_pass_before_the_fallback() {
    let mut picker = CloakedRoot::new(0x5678, CloakPurpose::Picker);
    let target = pos2(300.0, 260.0);
    let elsewhere = Some(eframe::egui::Rect::from_min_size(
        pos2(0.0, 0.0),
        vec2(350.0, 184.0),
    ));
    let landed = eframe::egui::Rect::from_min_size(target, vec2(350.0, 184.0));

    assert_eq!(picker.poll(Some(target), elsewhere), None);
    assert_eq!(picker.poll(Some(target), Some(landed)), Some(0x5678));
    assert!(!picker.record_uncloak_failure());
    assert_eq!(picker.poll(Some(target), elsewhere), Some(0x5678));
    assert!(!picker.record_uncloak_failure());
    assert_eq!(picker.poll(Some(target), elsewhere), Some(0x5678));
    assert!(picker.record_uncloak_failure());
}

#[test]
fn picker_uncloak_failure_clears_after_three_attempts() {
    let mut picker = CloakedRoot::new(0x5678, CloakPurpose::Picker);

    assert!(!picker.record_uncloak_failure());
    assert!(!picker.record_uncloak_failure());
    assert!(picker.record_uncloak_failure());
}

#[test]
fn splash_uncloak_failure_clears_after_one_attempt() {
    let mut splash = CloakedRoot::new(0x1234, CloakPurpose::Splash);

    assert!(splash.record_uncloak_failure());
}

#[test]
fn pending_picker_cloak_requests_immediate_repaint_over_other_schedules() {
    let splash = Duration::from_millis(16);
    for exposure in [WindowExposure::Hidden, WindowExposure::Shown] {
        for splash_delay in [None, Some(splash)] {
            assert_eq!(
                scheduled_repaint_delay(Some(CloakPurpose::Picker), splash_delay, exposure),
                Some(Duration::ZERO)
            );
        }
    }
}

#[test]
fn pending_splash_cloak_keeps_the_normal_splash_and_hidden_delays() {
    let splash = Duration::from_millis(16);

    assert_eq!(
        scheduled_repaint_delay(
            Some(CloakPurpose::Splash),
            Some(splash),
            WindowExposure::Shown
        ),
        Some(splash)
    );
    assert_eq!(
        scheduled_repaint_delay(Some(CloakPurpose::Splash), None, WindowExposure::Hidden),
        Some(Duration::from_millis(100))
    );
    assert_eq!(
        scheduled_repaint_delay(None, Some(splash), WindowExposure::Shown),
        Some(splash)
    );
    assert_eq!(
        scheduled_repaint_delay(None, None, WindowExposure::Shown),
        None
    );
}

#[test]
fn picker_cloak_arms_only_for_a_hidden_root_window() {
    assert!(should_arm_picker_cloak(Some(false)));
    assert!(!should_arm_picker_cloak(Some(true)));
    assert!(!should_arm_picker_cloak(None));
}

#[test]
fn pending_focus_arms_on_summon_and_clears_on_hide() {
    let mut pending = PendingFocus::default();
    pending.arm();
    assert!(pending.take_attempt(Some(true)));

    pending.arm();
    pending.clear();
    assert!(!pending.take_attempt(Some(true)));
}

#[test]
fn pending_focus_waits_for_a_visible_root() {
    let mut pending = PendingFocus::default();
    assert!(!pending.take_attempt(Some(true)));

    pending.arm();
    assert!(!pending.take_attempt(None));
    assert!(!pending.take_attempt(Some(false)));
    assert!(pending.take_attempt(Some(true)));
}

#[test]
fn pending_focus_clears_after_one_attempt() {
    let mut pending = PendingFocus::default();
    pending.arm();

    assert!(pending.take_attempt(Some(true)));
    assert!(!pending.take_attempt(Some(true)));
}

#[test]
fn placement_tolerance_accepts_rounding_but_not_a_different_position() {
    let target = pos2(300.0, 260.0);

    assert!(placement_landed(pos2(300.5, 259.5), target));
    assert!(placement_landed(target, target));
    assert!(!placement_landed(pos2(301.5, 260.0), target));
    assert!(!placement_landed(pos2(300.0, 258.5), target));
}

#[test]
fn splash_placement_target_is_recorded_and_cleared_when_the_splash_ends() {
    use rappel_core::SettingsKeeper;
    use rappel_core::{CursorMonitor, WorkArea};
    use rappel_ui_shell::{FrameEvents, UiShell};

    let mut shell = UiShell::new(SettingsKeeper::load(None));
    shell.begin_splash_launch();
    assert_eq!(shell.splash_placement_target(), None);

    let ctx = eframe::egui::Context::default();
    shell.logic(
        &ctx,
        FrameEvents {
            cursor_monitor: Some(CursorMonitor {
                work_area: WorkArea {
                    left: 0.0,
                    top: 0.0,
                    right: 1920.0,
                    bottom: 1032.0,
                },
                scale_factor: 1.0,
            }),
            ..Default::default()
        },
    );
    assert_eq!(shell.splash_placement_target(), Some(pos2(785.0, 424.0)));

    let cancel_ctx = eframe::egui::Context::default();
    shell.logic(
        &cancel_ctx,
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );
    assert_eq!(shell.splash_placement_target(), None);
}

#[test]
fn transparent_windows_clear_color_is_fully_transparent() {
    assert_eq!(TRANSPARENT_CLEAR_COLOR, [0.0, 0.0, 0.0, 0.0]);
}

#[test]
fn opaque_windows_clear_color_uses_panel_fill_with_opaque_alpha() {
    let visuals = eframe::egui::Visuals {
        panel_fill: eframe::egui::Color32::from_rgba_premultiplied(10, 20, 30, 128),
        ..Default::default()
    };

    assert_eq!(
        picker_clear_color(&visuals),
        [10.0 / 255.0, 20.0 / 255.0, 30.0 / 255.0, 1.0]
    );
}

#[test]
fn splash_repaint_delay_wins_over_hidden_poll() {
    let splash = Duration::from_millis(16);

    assert_eq!(
        repaint_delay(Some(splash), WindowExposure::Hidden),
        Some(splash)
    );
}

#[test]
fn hidden_window_repaints_at_the_poll_interval_without_a_splash() {
    assert_eq!(
        repaint_delay(None, WindowExposure::Hidden),
        Some(Duration::from_millis(100))
    );
}

#[test]
fn visible_picker_without_a_splash_delay_requests_no_repaint() {
    assert_eq!(repaint_delay(None, WindowExposure::Shown), None);
}

#[test]
fn window_deactivation_is_a_focus_loss() {
    assert!(focus_lost(&[Event::WindowFocused(false)]));
}

#[test]
fn focus_loss_is_found_among_duplicates_and_other_events() {
    let events = [
        Event::WindowFocused(true),
        Event::PointerMoved(pos2(1.0, 2.0)),
        Event::WindowFocused(false),
        Event::WindowFocused(false),
        Event::PointerButton {
            pos: pos2(3.0, 4.0),
            button: eframe::egui::PointerButton::Primary,
            pressed: true,
            modifiers: eframe::egui::Modifiers::NONE,
        },
    ];

    assert!(focus_lost(&events));
}

#[test]
fn activation_empty_and_unrelated_events_are_not_a_focus_loss() {
    assert!(!focus_lost(&[]));
    assert!(!focus_lost(&[Event::WindowFocused(true)]));
    assert!(!focus_lost(&[
        Event::PointerMoved(pos2(1.0, 2.0)),
        Event::WindowFocused(true),
    ]));
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(test: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "rappel-diagnostics-{}-{test}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn diagnostics_path(&self) -> PathBuf {
        self.0.join(DIAGNOSTICS_FILE)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn diagnostics_writer(dir: &TempDir) -> (PathBuf, impl tracing::Subscriber) {
    let file = dir.diagnostics_path();
    let subscriber = open_diagnostics_subscriber(&file).expect("diagnostics file ready");
    (file, subscriber)
}

#[test]
fn diagnostics_events_are_written_to_the_given_path() {
    let dir = TempDir::new("explicit-writer");
    let file = dir.0.join("nested").join("diagnostics.log");
    fs::create_dir_all(file.parent().unwrap()).unwrap();

    let subscriber = open_diagnostics_subscriber(&file).expect("diagnostics file ready");
    tracing::subscriber::with_default(subscriber, || {
        tracing::error!("clipboard write failed: denied");
    });

    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("ERROR"), "{text}");
    assert!(text.contains("clipboard write failed: denied"), "{text}");
    assert!(!dir.0.join("nested").join(DIAGNOSTICS_FILE).exists());
}

#[test]
fn the_diagnostics_file_is_truncated_at_the_given_path() {
    let dir = TempDir::new("explicit-path");
    let file = dir.0.join("nested").join("diagnostics.log");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "stale content\n").unwrap();

    let _subscriber = open_diagnostics_subscriber(&file).expect("diagnostics file ready");

    assert_eq!(fs::read_to_string(&file).unwrap(), "");
    assert!(!dir.0.join("nested").join(DIAGNOSTICS_FILE).exists());
}

#[test]
fn diagnostics_file_records_only_errors_after_truncating() {
    let dir = TempDir::new("errors");
    fs::write(dir.diagnostics_path(), "stale content\n").unwrap();

    let (file, subscriber) = diagnostics_writer(&dir);
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!("clipboard write failed: filtered");
        tracing::error!("clipboard write failed: denied");
        tracing::error!("clipboard monitor did not start: busy");
        tracing::error!("could not persist settings: io");
    });

    let text = fs::read_to_string(&file).unwrap();
    let lines: Vec<_> = text.lines().filter(|line| !line.is_empty()).collect();
    assert_eq!(lines.len(), 3, "{text}");
    for (line, message) in lines.iter().zip([
        "clipboard write failed: denied",
        "clipboard monitor did not start: busy",
        "could not persist settings: io",
    ]) {
        assert!(line.contains("ERROR"), "{line}");
        assert!(line.contains(message), "{line}");
    }
}

#[test]
fn unopenable_diagnostics_file_yields_no_subscriber() {
    let dir = TempDir::new("unopenable");
    let blocker = dir.0.join("not-a-directory");
    fs::write(&blocker, "block").unwrap();

    assert!(open_diagnostics_subscriber(&blocker.join(DIAGNOSTICS_FILE)).is_none());
}

#[test]
fn a_path_without_a_parent_or_file_name_yields_no_subscriber() {
    assert!(open_diagnostics_subscriber(Path::new("")).is_none());
    assert!(open_diagnostics_subscriber(Path::new("..")).is_none());
}

fn panic_hook_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[test]
fn installed_panic_hook_reports_once_and_chains() {
    let _guard = panic_hook_lock();
    let dir = TempDir::new("panic");
    let (file, subscriber) = diagnostics_writer(&dir);

    let original_hook = std::panic::take_hook();
    let previous_calls = Arc::new(AtomicUsize::new(0));
    let previous_calls_for_hook = Arc::clone(&previous_calls);
    let test_thread = std::thread::current().id();
    std::panic::set_hook(Box::new(move |_| {
        if std::thread::current().id() == test_thread {
            previous_calls_for_hook.fetch_add(1, Ordering::Relaxed);
        }
    }));
    install_panic_hook();

    tracing::subscriber::with_default(subscriber, || {
        let outcome = std::panic::catch_unwind(|| panic!("synthetic panic payload"));
        assert!(outcome.is_err());
    });

    std::panic::set_hook(original_hook);
    assert_eq!(previous_calls.load(Ordering::Relaxed), 1);

    let text = fs::read_to_string(&file).unwrap();
    let errors: Vec<_> = text.lines().filter(|line| line.contains("ERROR")).collect();
    assert_eq!(errors.len(), 1, "{text}");
    let event = errors[0];
    assert!(event.contains("synthetic panic payload"), "{event}");
    assert!(event.contains("panic.file="), "{event}");
    assert!(event.contains("panic.line="), "{event}");
    assert!(event.contains("panic.column="), "{event}");
    assert!(event.contains("backtrace="), "{event}");
}

#[test]
fn a_runtime_panic_message_is_withheld_from_diagnostics() {
    let _guard = panic_hook_lock();
    let dir = TempDir::new("panic-withheld");
    let (file, subscriber) = diagnostics_writer(&dir);

    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    install_panic_hook();

    let copied = String::from("é copied secret");
    let outcome = tracing::subscriber::with_default(subscriber, || {
        std::panic::catch_unwind(|| copied[1..].len())
    });
    std::panic::set_hook(original_hook);

    assert!(outcome.is_err());
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("panic message withheld"), "{text}");
    assert!(text.contains("panic.file="), "{text}");
    assert!(!text.contains("copied secret"), "{text}");
}

#[test]
fn panic_hook_without_subscriber_still_chains() {
    let _guard = panic_hook_lock();
    let original_hook = std::panic::take_hook();
    let previous_calls = Arc::new(AtomicUsize::new(0));
    let previous_calls_for_hook = Arc::clone(&previous_calls);
    let test_thread = std::thread::current().id();
    std::panic::set_hook(Box::new(move |_| {
        if std::thread::current().id() == test_thread {
            previous_calls_for_hook.fetch_add(1, Ordering::Relaxed);
        }
    }));
    install_panic_hook();

    let outcome = std::panic::catch_unwind(|| panic!("no subscriber"));
    std::panic::set_hook(original_hook);

    assert!(outcome.is_err());
    assert_eq!(previous_calls.load(Ordering::Relaxed), 1);
}

use eframe::egui::{
    Key, Modifiers, PointerButton, Pos2, RawInput, Rect, RequestRepaintInfo, Shape,
    ViewportCommand, ViewportId,
};
use rappel_core::{
    CapturedContent, CursorMonitor, Keybind, KeybindChange, KeybindKey, KeybindModifiers,
    KeybindRegistration, NativeShell, RestoreOutcome, SettingChange, Settings, SettingsKeeper,
    SettingsStore, ShellError, SizeBudget, WorkArea,
};
use rappel_ui_shell::UiShell;

use super::fake_shell::{DrainCounts, FakeShell, ShutdownSettings};
use super::{App, build_app};

#[derive(Clone, Debug)]
struct PaintedText {
    text: String,
    centre: Pos2,
    left: f32,
}

fn app_painted_texts(ui: &eframe::egui::Ui) -> Vec<PaintedText> {
    let mut texts = Vec::new();
    ui.painter().for_each_shape(|clipped| {
        if let Shape::Text(shape) = &clipped.shape {
            let rect = shape.galley.rect;
            let centre = rect.center();
            texts.push(PaintedText {
                text: shape.galley.job.text.clone(),
                centre: pos2(shape.pos.x + centre.x, shape.pos.y + centre.y),
                left: shape.pos.x + rect.left(),
            });
        }
    });
    texts
}

fn app_window_rect() -> Rect {
    Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))
}

struct AppFrame {
    texts: Vec<PaintedText>,
    commands: Vec<ViewportCommand>,
}

fn app_test_context() -> (eframe::egui::Context, Arc<Mutex<Vec<RequestRepaintInfo>>>) {
    let ctx = eframe::egui::Context::default();
    rappel_ui_shell::install_fonts(&ctx);
    rappel_ui_shell::install_style(&ctx);
    rappel_ui_shell::install_input_options(&ctx);
    let repaints = Arc::new(Mutex::new(Vec::new()));
    let observer = Arc::clone(&repaints);
    ctx.set_repaint_observer(move |info| {
        observer.lock().unwrap().push(info);
    });
    (ctx, repaints)
}

fn run_app_frame<S: NativeShell>(
    app: &mut App<S>,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
) -> AppFrame {
    let rect = app_window_rect();
    let mut raw = RawInput {
        screen_rect: Some(rect),
        events,
        ..Default::default()
    };
    let info = raw
        .viewports
        .get_mut(&ViewportId::ROOT)
        .expect("the root viewport");
    info.inner_rect = Some(rect);
    info.outer_rect = Some(rect);
    info.native_pixels_per_point = Some(1.0);
    let mut texts = Vec::new();
    let output = ctx.run_ui(raw, |ui| {
        app.frame_logic(ui.ctx());
        app.frame_ui(ui);
        texts = app_painted_texts(ui);
    });
    let commands = output
        .viewport_output
        .get(&ViewportId::ROOT)
        .map(|viewport| {
            viewport
                .commands
                .iter()
                .filter(|command| !matches!(command, ViewportCommand::SetTheme(_)))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    output.drop_without_applying_deltas();
    AppFrame { texts, commands }
}

fn find_app_text<'a>(texts: &'a [PaintedText], content: &str) -> &'a PaintedText {
    texts
        .iter()
        .find(|text| text.text == content)
        .unwrap_or_else(|| panic!("no painted text named {content:?}"))
}

fn find_leftmost_app_text<'a>(texts: &'a [PaintedText], content: &str) -> &'a PaintedText {
    texts
        .iter()
        .filter(|text| text.text == content)
        .min_by(|left, right| left.left.total_cmp(&right.left))
        .unwrap_or_else(|| panic!("no painted text named {content:?}"))
}

fn find_row_app_text<'a>(
    texts: &'a [PaintedText],
    row_label: &str,
    content: &str,
) -> &'a PaintedText {
    let label = find_app_text(texts, row_label);
    texts
        .iter()
        .find(|text| text.text == content && (text.centre.y - label.centre.y).abs() < 10.0)
        .unwrap_or_else(|| panic!("row {row_label:?} paints no text named {content:?}"))
}

fn click_app_at(pos: Pos2) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

fn key_app_event(key: Key, physical_key: Option<Key>, modifiers: Modifiers) -> Vec<Event> {
    vec![Event::Key {
        key,
        physical_key,
        pressed: true,
        repeat: false,
        modifiers,
    }]
}

fn click_gear_to_open_settings<S: NativeShell>(
    app: &mut App<S>,
    ctx: &eframe::egui::Context,
    screen: &AppFrame,
) -> AppFrame {
    let gear = find_app_text(&screen.texts, "\u{EB51}").centre;
    let _ = run_app_frame(app, ctx, click_app_at(gear));
    let _ = run_app_frame(app, ctx, Vec::new());
    run_app_frame(app, ctx, Vec::new())
}

fn visibility_commands(frame: &AppFrame) -> Vec<bool> {
    frame
        .commands
        .iter()
        .filter_map(|command| match command {
            ViewportCommand::Visible(visible) => Some(*visible),
            _ => None,
        })
        .collect()
}

fn assert_requests_immediate_repaint(
    repaints: &Arc<Mutex<Vec<RequestRepaintInfo>>>,
    message: &str,
) {
    assert!(
        repaints
            .lock()
            .unwrap()
            .iter()
            .any(|info| info.delay == Duration::ZERO),
        "{message}"
    );
}

#[derive(Clone, Copy)]
enum VisibilityEdge {
    Workspace,
    Exposure,
    Concealment,
}

fn assert_visibility_edge_frame(before: DrainCounts, after: DrainCounts, edge: VisibilityEdge) {
    assert_eq!(
        after.workspace_change_calls,
        before.workspace_change_calls + 1
    );
    assert_eq!(after.window_exposed_calls, before.window_exposed_calls + 1);
    assert_eq!(
        after.window_concealed_calls,
        before.window_concealed_calls + 1
    );
    assert_eq!(
        after.workspace_changes_taken,
        before.workspace_changes_taken + usize::from(matches!(edge, VisibilityEdge::Workspace))
    );
    assert_eq!(
        after.window_exposures_taken,
        before.window_exposures_taken + usize::from(matches!(edge, VisibilityEdge::Exposure))
    );
    assert_eq!(
        after.window_concealments_taken,
        before.window_concealments_taken + usize::from(matches!(edge, VisibilityEdge::Concealment))
    );
}

#[test]
fn startup_starts_the_port_and_queues_keybind_registration_for_the_first_frame() {
    let (ctx, repaints) = app_test_context();
    let mut fake = FakeShell::new();
    fake.push_keybind_registration(KeybindRegistration::Failed);
    let keeper = SettingsKeeper::load(None);
    let default_budget = keeper.values().size_budget;
    let saved_keybind = keeper.values().keybind;
    let mut app = build_app(fake, keeper, &ctx);

    let starts = app.native.start_calls();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].size_budget, default_budget);
    assert_eq!(app.native.start_keybind_calls(), vec![saved_keybind]);
    assert_eq!(app.native.remaining_keybind_registrations(), 1);
    assert_eq!(app.native.drain_counts().keybind_registration_calls, 0);

    repaints.lock().unwrap().clear();
    let wake = starts[0].wake.clone();
    wake();
    assert_requests_immediate_repaint(
        &repaints,
        "the stored wake signal did not request an immediate repaint",
    );

    let first = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(app.native.remaining_keybind_registrations(), 0);
    assert_eq!(app.native.drain_counts().keybind_registrations_taken, 1);
    #[cfg(not(target_os = "windows"))]
    {
        find_app_text(&first.texts, "Settings");

        let escape = run_app_frame(
            &mut app,
            &ctx,
            key_app_event(Key::Escape, None, Modifiers::NONE),
        );
        assert_eq!(app.native.hide_count(), 0);
        assert!(!app.shell.is_hidden());
        assert!(!visibility_commands(&escape).contains(&false));
        assert!(!escape.texts.iter().any(|text| text.text == "Settings"));
    }
    #[cfg(target_os = "windows")]
    {
        assert!(app.shell.is_hidden());
        assert!(!first.texts.iter().any(|text| text.text == "Settings"));
    }
}

#[test]
fn a_start_failure_is_logged_without_skipping_keybind_registration() {
    let (ctx, _repaints) = app_test_context();
    let dir = TempDir::new("start-failure");
    let (file, subscriber) = diagnostics_writer(&dir);
    let mut failing = FakeShell::new();
    failing.set_start_error(Some(ShellError::Monitor("busy".to_string())));
    let failing_app = tracing::subscriber::with_default(subscriber, || {
        build_app(failing, SettingsKeeper::load(None), &ctx)
    });
    assert_eq!(failing_app.native.start_calls().len(), 1);
    assert_eq!(failing_app.native.start_keybind_calls().len(), 1);
    let log = fs::read_to_string(&file).unwrap();
    assert!(
        log.contains("clipboard monitor did not start: clipboard monitor: busy"),
        "{log}"
    );
}

#[test]
fn captures_drained_from_the_port_reach_history_and_stage_a_write() {
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    let _ = run_app_frame(&mut app, &ctx, Vec::new());

    app.native.push_capture(CapturedContent::text("alpha"));
    let capture_frame = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(app.native.remaining_captures(), 0);
    assert_eq!(app.native.drain_counts().captures_taken, 1);
    find_app_text(&capture_frame.texts, "alpha");

    let _ = run_app_frame(
        &mut app,
        &ctx,
        key_app_event(Key::Enter, None, Modifiers::NONE),
    );
    let writes = app.native.write_calls();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].content.display_text(), "alpha");
    assert_eq!(writes[0].outcome, Ok(()));
    assert_eq!(app.native.remaining_captures(), 0);
    assert_eq!(app.native.drain_counts().captures_taken, 1);
}

#[test]
fn restore_outcomes_from_the_port_promote_and_hide_through_the_port() {
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    let _ = run_app_frame(&mut app, &ctx, Vec::new());

    app.native.push_capture(CapturedContent::text("alpha"));
    app.native.push_capture(CapturedContent::text("beta"));
    let capture_frame = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(app.native.remaining_captures(), 0);
    assert!(
        find_leftmost_app_text(&capture_frame.texts, "beta")
            .centre
            .y
            < find_leftmost_app_text(&capture_frame.texts, "alpha")
                .centre
                .y
    );

    let _ = run_app_frame(
        &mut app,
        &ctx,
        key_app_event(Key::Enter, None, Modifiers::NONE),
    );
    let writes = app.native.write_calls();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].content.display_text(), "alpha");

    app.native.push_restore_outcome(RestoreOutcome::Accepted);
    let frame = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(app.native.remaining_restore_outcomes(), 0);
    assert_eq!(app.native.drain_counts().restore_outcomes_taken, 1);
    assert_eq!(app.native.hide_count(), 1);
    assert!(app.shell.is_hidden());
    assert!(
        frame
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::Visible(false)))
    );
    assert!(
        find_leftmost_app_text(&frame.texts, "alpha").centre.y
            < find_leftmost_app_text(&frame.texts, "beta").centre.y
    );
}

#[test]
fn focus_loss_hides_and_a_keybind_press_summons() {
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    let _ = run_app_frame(&mut app, &ctx, Vec::new());

    let hidden = run_app_frame(&mut app, &ctx, vec![Event::WindowFocused(false)]);
    assert_eq!(app.native.focus_lost_edges().last(), Some(&true));
    assert_eq!(app.native.hide_count(), 1);
    assert!(app.shell.is_hidden());
    assert!(
        hidden
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::Visible(false)))
    );

    app.native.set_keybind_pressed(true);
    let shown = run_app_frame(&mut app, &ctx, Vec::new());
    assert!(!app.native.keybind_pressed_armed());
    assert_eq!(app.native.drain_counts().keybinds_taken, 1);
    assert_eq!(app.native.summon_count(), 1);
    assert!(!app.shell.is_hidden());
    assert!(
        shown
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::Visible(true)))
    );
}

#[test]
fn workspace_exposure_and_concealment_edges_reach_the_ui_shell() {
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    let settled = app.native.drain_counts();

    app.native.set_workspace_changed(true);
    let hidden = run_app_frame(&mut app, &ctx, Vec::new());
    let after_workspace = app.native.drain_counts();
    assert_visibility_edge_frame(settled, after_workspace, VisibilityEdge::Workspace);
    assert!(!app.native.workspace_changed_armed());
    assert_eq!(app.native.hide_count(), 1);
    assert!(app.shell.is_hidden());
    assert!(visibility_commands(&hidden).contains(&false));

    app.native.set_window_exposed(true);
    let exposed = run_app_frame(&mut app, &ctx, Vec::new());
    let after_exposed = app.native.drain_counts();
    assert_visibility_edge_frame(after_workspace, after_exposed, VisibilityEdge::Exposure);
    assert!(!app.native.window_exposed_armed());
    assert!(!app.shell.is_hidden());
    assert_eq!(app.native.summon_count(), 0);
    assert_eq!(app.native.hide_count(), 1);
    assert!(visibility_commands(&exposed).is_empty());

    app.native.set_window_concealed(true);
    let concealed = run_app_frame(&mut app, &ctx, Vec::new());
    assert_visibility_edge_frame(
        after_exposed,
        app.native.drain_counts(),
        VisibilityEdge::Concealment,
    );
    assert!(!app.native.window_concealed_armed());
    assert!(app.shell.is_hidden());
    assert_eq!(app.native.summon_count(), 0);
    assert_eq!(app.native.hide_count(), 1);
    assert!(visibility_commands(&concealed).is_empty());
}

#[test]
fn cursor_monitor_from_the_port_places_the_first_summon() {
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    app.native.set_cursor_monitor(Some(CursorMonitor {
        work_area: WorkArea {
            left: 0.0,
            top: 0.0,
            right: 1920.0,
            bottom: 1032.0,
        },
        scale_factor: 1.0,
    }));
    let frame = run_app_frame(&mut app, &ctx, Vec::new());
    #[cfg(not(target_os = "windows"))]
    let expected = vec![
        ViewportCommand::OuterPosition(pos2(560.0, 216.0)),
        ViewportCommand::Visible(true),
        ViewportCommand::Focus,
    ];
    #[cfg(target_os = "windows")]
    let expected = vec![
        ViewportCommand::OuterPosition(pos2(560.0, 216.0)),
        ViewportCommand::Visible(true),
    ];
    assert_eq!(frame.commands, expected);
    assert_eq!(app.native.cursor_monitor_calls(), 1);

    let (none_ctx, _none_repaints) = app_test_context();
    let mut none_app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    let none_frame = run_app_frame(&mut none_app, &none_ctx, Vec::new());
    #[cfg(not(target_os = "windows"))]
    let expected = vec![ViewportCommand::Visible(true), ViewportCommand::Focus];
    #[cfg(target_os = "windows")]
    let expected = vec![ViewportCommand::Visible(true)];
    assert_eq!(none_frame.commands, expected);
    assert_eq!(none_app.native.cursor_monitor_calls(), 1);
}

#[cfg(not(target_os = "windows"))]
fn assert_non_windows_summon_shows_then_focuses(
    cursor_monitor: Option<CursorMonitor>,
    expected_commands: Vec<ViewportCommand>,
) {
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    app.native.set_cursor_monitor(cursor_monitor);
    let _ = run_app_frame(&mut app, &ctx, Vec::new());

    let hidden = run_app_frame(&mut app, &ctx, vec![Event::WindowFocused(false)]);
    assert_eq!(hidden.commands, vec![ViewportCommand::Visible(false)]);
    assert_eq!(app.native.hide_count(), 1);
    assert!(app.shell.is_hidden());

    app.native.set_keybind_pressed(true);
    let shown = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(shown.commands, expected_commands);
    assert_eq!(app.native.summon_count(), 1);
    assert!(!app.shell.is_hidden());

    let idle = run_app_frame(&mut app, &ctx, Vec::new());
    assert!(
        !idle
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::Focus))
    );
    assert!(visibility_commands(&idle).is_empty());
}

#[cfg(not(target_os = "windows"))]
#[test]
fn a_non_windows_summon_after_hide_moves_shows_then_focuses() {
    assert_non_windows_summon_shows_then_focuses(
        Some(CursorMonitor {
            work_area: WorkArea {
                left: 0.0,
                top: 0.0,
                right: 1920.0,
                bottom: 1032.0,
            },
            scale_factor: 1.0,
        }),
        vec![
            ViewportCommand::OuterPosition(pos2(560.0, 216.0)),
            ViewportCommand::Visible(true),
            ViewportCommand::Focus,
        ],
    );
}

#[cfg(not(target_os = "windows"))]
#[test]
fn a_non_windows_summon_without_a_monitor_shows_then_focuses() {
    assert_non_windows_summon_shows_then_focuses(
        None,
        vec![ViewportCommand::Visible(true), ViewportCommand::Focus],
    );
}

#[test]
fn a_write_failure_logs_rejects_the_selection_and_repaints() {
    let dir = TempDir::new("write-failure-repaint");
    let (file, subscriber) = diagnostics_writer(&dir);
    let (ctx, repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    app.native.push_capture(CapturedContent::text("alpha"));
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    app.native
        .set_write_error(Some(ShellError::Write("denied".to_string())));
    repaints.lock().unwrap().clear();

    tracing::subscriber::with_default(subscriber, || {
        let _ = run_app_frame(
            &mut app,
            &ctx,
            key_app_event(Key::Enter, None, Modifiers::NONE),
        );
    });

    let writes = app.native.write_calls();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].content.display_text(), "alpha");
    assert_eq!(
        writes[0].outcome,
        Err(ShellError::Write("denied".to_string()))
    );
    let log = fs::read_to_string(&file).unwrap();
    assert!(
        log.contains("clipboard write failed: clipboard write: denied"),
        "{log}"
    );
    assert_requests_immediate_repaint(
        &repaints,
        "the failed write did not request a zero-delay repaint",
    );

    let rejected = run_app_frame(&mut app, &ctx, Vec::new());
    assert!(!app.shell.is_hidden());
    assert_eq!(app.native.hide_count(), 0);
    assert!(
        !rejected
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::Visible(false)))
    );
    assert!(app.queued_restore_outcomes.is_empty());
    assert_eq!(app.native.write_calls().len(), 1);

    app.native.set_write_error(None);
    let _ = run_app_frame(
        &mut app,
        &ctx,
        key_app_event(Key::Enter, None, Modifiers::NONE),
    );
    let writes = app.native.write_calls();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[1].content.display_text(), "alpha");
    assert_eq!(writes[1].outcome, Ok(()));
}

#[test]
fn a_keybind_change_rebinds_through_the_port_and_drains_the_outcome() {
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    let initial = run_app_frame(&mut app, &ctx, Vec::new());
    let settled = click_gear_to_open_settings(&mut app, &ctx, &initial);
    let field = find_app_text(&settled.texts, "ctrl+alt+h").centre;
    let _ = run_app_frame(&mut app, &ctx, click_app_at(field));
    let _ = run_app_frame(&mut app, &ctx, Vec::new());

    app.native
        .set_rebind_registration(Some(KeybindRegistration::Failed));
    let taken_before = app.native.drain_counts().keybind_registrations_taken;
    let frame = run_app_frame(
        &mut app,
        &ctx,
        key_app_event(Key::K, Some(Key::K), Modifiers::CTRL),
    );

    let current = Keybind::new(
        KeybindModifiers {
            ctrl: true,
            ..KeybindModifiers::default()
        },
        KeybindKey::KeyK,
    );
    assert_eq!(
        app.native.rebind_keybind_calls(),
        vec![KeybindChange {
            previous: Keybind::default(),
            current,
        }]
    );
    assert_eq!(
        app.native.drain_counts().keybind_registrations_taken,
        taken_before + 1
    );
    assert_eq!(app.native.remaining_keybind_registrations(), 0);
    assert_eq!(app.shell.settings().keybind, current);
    find_app_text(&frame.texts, "Required");
    find_app_text(&frame.texts, "Press a key combination…");
}

#[test]
fn a_size_budget_change_reaches_the_port_once() {
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    let initial = run_app_frame(&mut app, &ctx, Vec::new());
    assert!(app.native.set_size_budget_calls().is_empty());
    let settled = click_gear_to_open_settings(&mut app, &ctx, &initial);
    assert!(app.native.set_size_budget_calls().is_empty());

    let value = find_row_app_text(&settled.texts, "Total History Size Budget", "256").centre;
    let _ = run_app_frame(&mut app, &ctx, click_app_at(value));
    assert!(app.native.set_size_budget_calls().is_empty());

    let _ = run_app_frame(&mut app, &ctx, vec![Event::Text("512".to_owned())]);
    let expected = SizeBudget::new(512 * 1024 * 1024);
    assert_eq!(app.native.set_size_budget_calls(), vec![expected]);

    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(app.native.set_size_budget_calls(), vec![expected]);
}

#[test]
fn exit_shuts_down_the_shell() {
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(app.native.shutdown_count(), 0);

    app.exit();

    assert_eq!(app.native.shutdown_count(), 1);
}

#[test]
fn exit_flushes_dirty_settings_before_shutdown() {
    let dir = TempDir::new("exit-flush");
    let store = SettingsStore::at(dir.0.join("settings.toml"));
    let mut keeper = SettingsKeeper::load(Some(store.clone()));
    keeper
        .apply(SettingChange::MaxEntries(4321))
        .expect("the change is valid");
    assert_eq!(store.load().max_entries, 1000);
    let mut fake = FakeShell::new();
    fake.set_shutdown_settings_probe(store.path().to_path_buf());
    let mut app = App::new(UiShell::new(keeper), fake);

    app.exit();

    assert_eq!(app.native.shutdown_count(), 1);
    let ShutdownSettings::Observed(observed) = app.native.shutdown_observed_settings() else {
        panic!("the settings file was not observed when shutdown ran");
    };
    assert_eq!(SettingsStore::parse(&observed).max_entries, 4321);
    assert_eq!(store.load().max_entries, 4321);
}

#[test]
fn exit_with_clean_settings_leaves_the_file_untouched() {
    let dir = TempDir::new("exit-clean-settings");
    let store = SettingsStore::at(dir.0.join("settings.toml"));
    store.save(&Settings::default()).unwrap();
    let mut app = App::new(
        UiShell::new(SettingsKeeper::load(Some(store.clone()))),
        FakeShell::new(),
    );
    let sentinel = "# untouched\n";
    fs::write(store.path(), sentinel).unwrap();

    app.exit();

    assert_eq!(app.native.shutdown_count(), 1);
    assert_eq!(fs::read_to_string(store.path()).unwrap(), sentinel);
}

#[test]
fn exit_logs_one_persist_error_on_a_failing_store_and_still_shuts_down() {
    let dir = TempDir::new("exit-flush-failure");
    let blocker = dir.0.join("blocked");
    fs::write(&blocker, "block").unwrap();
    let store = SettingsStore::at(blocker.join("settings.toml"));
    let mut keeper = SettingsKeeper::load(Some(store));
    keeper
        .apply(SettingChange::MaxEntries(4321))
        .expect("the change is valid");
    let (file, subscriber) = diagnostics_writer(&dir);
    let mut app = App::new(UiShell::new(keeper), FakeShell::new());

    tracing::subscriber::with_default(subscriber, || {
        app.exit();
    });

    assert_eq!(app.native.shutdown_count(), 1);
    let log = fs::read_to_string(&file).unwrap();
    let errors: Vec<_> = log
        .lines()
        .filter(|line| line.contains("could not persist settings"))
        .collect();
    assert_eq!(errors.len(), 1, "{log}");
    assert!(errors[0].contains("ERROR"), "{log}");
    assert_eq!(
        log.lines().filter(|line| line.contains("ERROR")).count(),
        1,
        "{log}"
    );
}

#[test]
fn quit_after_failed_hide_flush_retries_and_persists() {
    let dir = TempDir::new("hide-failure-then-quit");
    let blocker = dir.0.join("blocked");
    fs::write(&blocker, "block").unwrap();
    let store = SettingsStore::at(blocker.join("settings.toml"));
    let mut keeper = SettingsKeeper::load(Some(store.clone()));
    keeper
        .apply(SettingChange::MaxEntries(4321))
        .expect("the change is valid");
    let (file, subscriber) = diagnostics_writer(&dir);
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(keeper), FakeShell::new());

    tracing::subscriber::with_default(subscriber, || {
        let _ = run_app_frame(&mut app, &ctx, Vec::new());
        let _ = run_app_frame(&mut app, &ctx, vec![Event::WindowFocused(false)]);
    });
    assert_eq!(app.native.hide_count(), 1);
    assert!(app.shell.is_hidden());
    assert!(!store.path().exists());
    let log = fs::read_to_string(&file).unwrap();
    assert_eq!(
        log.lines()
            .filter(|line| line.contains("could not persist settings"))
            .count(),
        1,
        "{log}"
    );

    fs::remove_file(&blocker).unwrap();
    app.exit();

    assert_eq!(app.native.shutdown_count(), 1);
    assert_eq!(store.load().max_entries, 4321);
    let log = fs::read_to_string(&file).unwrap();
    assert_eq!(
        log.lines().filter(|line| line.contains("ERROR")).count(),
        1,
        "{log}"
    );
}
