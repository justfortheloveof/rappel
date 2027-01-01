//! Process startup: the diagnostics file and subscriber, the panic hook that
//! reports through them, and the supervised app run.

use std::any::Any;
use std::cell::RefCell;
use std::fmt::Display;
use std::fs::{self, OpenOptions};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;

use tracing::Dispatch;
use tracing_appender::rolling::RollingFileAppender;
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::fmt::{self, MakeWriter};
use tracing_subscriber::prelude::*;

use crate::paths::PREVIOUS_DIAGNOSTICS_FILE;

thread_local! {
    /// What the panic hook last saw on this thread, so that a background
    /// panic cannot supply the text of the notice.
    static PANIC_DETAIL: RefCell<Option<String>> = const { RefCell::new(None) };
}

const HAS_CONSOLE: bool = cfg!(any(debug_assertions, feature = "dev-console"));

/// Names a writer type because a bare `None` would leave it undetermined.
pub(crate) const NO_CONSOLE: Option<fn() -> io::Stderr> = None;

/// Runs the app with its failures recorded in the diagnostics file. An error or
/// a panic that ends the run is also passed to `notify`, then returned or
/// resumed.
pub fn run<E: Display>(
    diagnostics: Option<&Path>,
    app: impl FnOnce() -> Result<(), E>,
    notify: impl FnOnce(&str),
) -> Result<(), E> {
    let available_log = install_diagnostics(diagnostics);
    install_panic_hook();
    supervise(available_log, app, notify)
}

/// Keeps the last non-empty diagnostics file as the previous one, then opens
/// the current file for appending.
///
/// The file is opened here first because `tracing_appender::rolling::never`
/// panics when it cannot open it. Returns `None` when the path has no parent
/// or file name, or when the file cannot be opened.
pub(crate) fn open_diagnostics_file(path: &Path) -> Option<RollingFileAppender> {
    let root = path.parent()?;
    let file_name = path.file_name()?;
    fs::create_dir_all(root).ok()?;
    keep_previous_diagnostics(path);
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()?;
    Some(tracing_appender::rolling::never(root, file_name))
}

/// The file receives only Rappel's own errors, because library messages may
/// quote clipboard content.
pub(crate) fn diagnostics_subscriber<W>(
    file: Option<RollingFileAppender>,
    console: Option<W>,
) -> impl tracing::Subscriber
where
    W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
{
    // The prefix also matches the other Rappel crates.
    let rappel_errors = Targets::new().with_target("rappel", LevelFilter::ERROR);
    let file_layer = file.map(|writer| {
        fmt::layer()
            .with_ansi(false)
            .with_writer(writer)
            .with_filter(rappel_errors)
    });
    let console_layer = console.map(|writer| {
        fmt::layer()
            .with_ansi(false)
            .with_writer(writer)
            .with_filter(LevelFilter::DEBUG)
    });
    tracing_subscriber::registry()
        .with(file_layer)
        .with(console_layer)
}

/// A failed rename is ignored: the old content then stays in the current file.
fn keep_previous_diagnostics(path: &Path) {
    let has_content = fs::metadata(path).is_ok_and(|log| log.is_file() && log.len() > 0);
    if has_content {
        let _ = fs::rename(path, path.with_file_name(PREVIOUS_DIAGNOSTICS_FILE));
    }
}

/// Startup installs the only global subscriber; a pre-existing one (for
/// example a test harness's) is left untouched.
///
/// Returns the path only when events really reach that file.
fn install_diagnostics(path: Option<&Path>) -> Option<&Path> {
    let file = path.and_then(open_diagnostics_file);
    let has_file = file.is_some();
    let installed = if HAS_CONSOLE {
        install_with_log_forwarding(Dispatch::new(diagnostics_subscriber(
            file,
            Some(io::stderr),
        )))
    } else {
        has_file
            && tracing::subscriber::set_global_default(diagnostics_subscriber(file, NO_CONSOLE))
                .is_ok()
    };
    path.filter(|_| has_file && installed)
}

/// Unlike `set_global_default`, `try_init` also forwards `log` records. It
/// fails too when only that forwarding fails, so its result does not tell
/// whether the subscriber was installed. A rejected subscriber is dropped,
/// while an installed one lives as long as the process.
fn install_with_log_forwarding(subscriber: Dispatch) -> bool {
    let installed = subscriber.downgrade();
    let _ = subscriber.try_init();
    installed.upgrade().is_some()
}

/// Only a fixed `&'static str` message is used. A message built at runtime can
/// quote clipboard content, as a failed string slice does, so it is withheld
/// and the location and backtrace identify the panic instead.
fn panic_message(payload: &(dyn Any + Send)) -> &'static str {
    if let Some(fixed) = payload.downcast_ref::<&'static str>() {
        fixed
    } else if payload.is::<String>() {
        "panic message withheld"
    } else {
        "panic with a non-string payload"
    }
}

/// Called from the panic hook, where a second panic would abort the process, so
/// an unavailable slot is skipped.
fn store_panic_detail(detail: String) {
    let _ = PANIC_DETAIL.try_with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut() {
            *slot = Some(detail);
        }
    });
}

fn take_panic_detail() -> Option<String> {
    PANIC_DETAIL.take()
}

/// Panic details go through the active subscriber so a console-detached build
/// still records them; with no subscriber the event is dropped.
fn report_panic(info: &std::panic::PanicHookInfo<'_>) {
    let message = panic_message(info.payload());
    let location = info.location();
    let file = location.map_or("unknown", |location| location.file());
    let line = location.map_or(0, |location| location.line());
    let column = location.map_or(0, |location| location.column());

    store_panic_detail(format!("{message} ({file}:{line}:{column})"));
    tracing::error!(
        panic.file = file,
        panic.line = line,
        panic.column = column,
        backtrace = %std::backtrace::Backtrace::force_capture(),
        "{message}"
    );
}

/// Global and installed once at startup: `set_hook` panics on a panicking
/// thread, and panics before `main()` runs cannot be captured.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report_panic(info);
        previous(info);
    }));
}

/// Runs the app and, when it ends in failure, notifies once after it has
/// unwound.
fn supervise<E: Display>(
    available_log: Option<&Path>,
    app: impl FnOnce() -> Result<(), E>,
    notify: impl FnOnce(&str),
) -> Result<(), E> {
    // A panic caught before this run must not describe it.
    take_panic_detail();
    match catch_unwind(AssertUnwindSafe(app)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => {
            tracing::error!("rappel stopped: {error}");
            notify(&fatal_notice(available_log, &error.to_string()));
            Err(error)
        }
        Err(payload) => {
            let detail =
                take_panic_detail().unwrap_or_else(|| panic_message(payload.as_ref()).to_owned());
            notify(&fatal_notice(available_log, &detail));
            resume_unwind(payload)
        }
    }
}

fn fatal_notice(available_log: Option<&Path>, detail: &str) -> String {
    let details = match available_log {
        Some(log) => format!("Details were saved to:\n{}", log.display()),
        None => format!("Details could not be saved:\n{detail}"),
    };
    format!("Rappel ran into a problem and has to close.\n\n{details}")
}

#[cfg(test)]
mod tests {
    use std::any::Any;
    use std::cell::RefCell;
    use std::fs::{self, File};
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard};

    use super::{
        NO_CONSOLE, diagnostics_subscriber, install_panic_hook, open_diagnostics_file, supervise,
    };
    use crate::diagnostics_fixture::{TempDir, diagnostics_writer};
    use crate::paths::DIAGNOSTICS_FILE;

    #[test]
    fn diagnostics_events_are_written_to_the_given_path() {
        let dir = TempDir::new("explicit-writer");
        let file = dir.0.join("nested").join("diagnostics.log");
        fs::create_dir_all(file.parent().unwrap()).unwrap();

        let writer = open_diagnostics_file(&file).expect("diagnostics file ready");
        let subscriber = diagnostics_subscriber(Some(writer), NO_CONSOLE);
        tracing::subscriber::with_default(subscriber, || {
            tracing::error!("clipboard write failed: denied");
        });

        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("ERROR"), "{text}");
        assert!(text.contains("clipboard write failed: denied"), "{text}");
        assert!(!dir.0.join("nested").join(DIAGNOSTICS_FILE).exists());
    }

    #[test]
    fn a_non_empty_log_replaces_the_previous_file() {
        let dir = TempDir::new("keep-previous");
        let previous = dir.0.join("rappel.previous.log");
        fs::write(dir.diagnostics_path(), "last failure\n").unwrap();
        fs::write(&previous, "older failure\n").unwrap();

        let (file, _subscriber) = diagnostics_writer(&dir);

        assert_eq!(fs::read_to_string(&previous).unwrap(), "last failure\n");
        assert_eq!(fs::read_to_string(&file).unwrap(), "");
    }

    #[test]
    fn an_empty_log_leaves_the_previous_file_untouched() {
        let dir = TempDir::new("empty-log");
        let previous = dir.0.join("rappel.previous.log");
        fs::write(dir.diagnostics_path(), "").unwrap();
        fs::write(&previous, "older failure\n").unwrap();

        let (file, _subscriber) = diagnostics_writer(&dir);

        assert_eq!(fs::read_to_string(&previous).unwrap(), "older failure\n");
        assert_eq!(fs::read_to_string(&file).unwrap(), "");
    }

    #[test]
    fn a_missing_log_creates_no_previous_file() {
        let dir = TempDir::new("missing-log");

        let (file, _subscriber) = diagnostics_writer(&dir);

        assert!(!dir.0.join("rappel.previous.log").exists());
        assert_eq!(fs::read_to_string(&file).unwrap(), "");
    }

    #[test]
    fn a_log_that_cannot_be_moved_is_kept_and_appended_to() {
        let dir = TempDir::new("blocked-previous");
        fs::write(dir.diagnostics_path(), "last failure\n").unwrap();
        fs::create_dir(dir.0.join("rappel.previous.log")).unwrap();

        let (file, subscriber) = diagnostics_writer(&dir);
        tracing::subscriber::with_default(subscriber, || {
            tracing::error!("clipboard write failed: denied");
        });

        let text = fs::read_to_string(&file).unwrap();
        let appended = text
            .strip_prefix("last failure\n")
            .expect("old content kept");
        assert!(
            appended.contains("clipboard write failed: denied"),
            "{text}"
        );
    }

    #[test]
    fn diagnostics_file_records_only_rappel_errors_after_moving_old_content() {
        let dir = TempDir::new("errors");
        fs::write(dir.diagnostics_path(), "stale content\n").unwrap();

        let (file, subscriber) = diagnostics_writer(&dir);
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("clipboard write failed: filtered");
            tracing::error!(target: "winit", "library failure: filtered");
            tracing::error!("clipboard write failed: denied");
            tracing::error!("clipboard monitor did not start: busy");
            tracing::error!(target: "rappel_core", "could not persist settings: io");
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
    fn console_records_debug_and_above_from_every_target_outside_the_file() {
        let dir = TempDir::new("console");
        let file = dir.diagnostics_path();
        let console = dir.0.join("console.txt");

        let subscriber = diagnostics_subscriber(
            open_diagnostics_file(&file),
            Some(File::create(&console).unwrap()),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::trace!(target: "eframe", "repaint requested");
            tracing::debug!(target: "eframe", "using glow renderer");
            tracing::error!("clipboard write failed: denied");
        });

        let printed = fs::read_to_string(&console).unwrap();
        let lines: Vec<_> = printed.lines().collect();
        assert_eq!(lines.len(), 2, "{printed}");
        assert!(
            lines[0].contains("DEBUG eframe: using glow renderer"),
            "{printed}"
        );
        assert!(
            lines[1].contains("clipboard write failed: denied"),
            "{printed}"
        );
        assert!(!printed.contains('\u{1b}'), "{printed:?}");

        let recorded = fs::read_to_string(&file).unwrap();
        assert_eq!(recorded.lines().count(), 1, "{recorded}");
        assert!(
            recorded.contains("clipboard write failed: denied"),
            "{recorded}"
        );
    }

    #[test]
    fn console_works_without_a_file() {
        let dir = TempDir::new("console-only");
        let console = dir.0.join("console.txt");

        let subscriber = diagnostics_subscriber(None, Some(File::create(&console).unwrap()));
        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!(target: "eframe", "using glow renderer");
        });

        let printed = fs::read_to_string(&console).unwrap();
        assert!(printed.contains("using glow renderer"), "{printed}");
    }

    #[test]
    fn unopenable_diagnostics_file_yields_no_writer() {
        let dir = TempDir::new("unopenable");
        let blocker = dir.0.join("not-a-directory");
        fs::write(&blocker, "block").unwrap();

        assert!(open_diagnostics_file(&blocker.join(DIAGNOSTICS_FILE)).is_none());
    }

    #[test]
    fn a_path_without_a_parent_or_file_name_yields_no_writer() {
        assert!(open_diagnostics_file(Path::new("")).is_none());
        assert!(open_diagnostics_file(Path::new("..")).is_none());
    }

    fn panic_hook_lock() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Silences the default panic output and restores the original hook even
    /// when `run` panics.
    fn with_panic_hook<T>(run: impl FnOnce() -> T) -> T {
        let _guard = panic_hook_lock();
        let original_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        install_panic_hook();
        let outcome = catch_unwind(AssertUnwindSafe(run));
        std::panic::set_hook(original_hook);
        outcome.unwrap_or_else(|payload| resume_unwind(payload))
    }

    /// Installs a counting previous hook filtered to this thread, then chains
    /// the production panic hook on top. Restores the original hook even when
    /// `run` unwinds.
    fn with_counting_previous_hook<T>(run: impl FnOnce() -> T) -> (T, usize) {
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
        let outcome = catch_unwind(AssertUnwindSafe(run));
        std::panic::set_hook(original_hook);
        let value = outcome.unwrap_or_else(|payload| resume_unwind(payload));
        (value, previous_calls.load(Ordering::Relaxed))
    }

    #[test]
    fn installed_panic_hook_reports_once_and_chains() {
        let dir = TempDir::new("panic");
        let (file, subscriber) = diagnostics_writer(&dir);

        let (_, previous_calls) = with_counting_previous_hook(|| {
            tracing::subscriber::with_default(subscriber, || {
                let outcome = std::panic::catch_unwind(|| panic!("synthetic panic payload"));
                assert!(outcome.is_err());
            });
        });

        assert_eq!(previous_calls, 1);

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
        let dir = TempDir::new("panic-withheld");
        let (file, subscriber) = diagnostics_writer(&dir);

        let copied = String::from("é copied secret");
        let outcome = with_panic_hook(|| {
            tracing::subscriber::with_default(subscriber, || {
                std::panic::catch_unwind(|| copied[1..].len())
            })
        });

        assert!(outcome.is_err());
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("panic message withheld"), "{text}");
        assert!(text.contains("panic.file="), "{text}");
        assert!(!text.contains("copied secret"), "{text}");
    }

    #[test]
    fn panic_hook_without_subscriber_still_chains() {
        let (outcome, previous_calls) =
            with_counting_previous_hook(|| std::panic::catch_unwind(|| panic!("no subscriber")));

        assert!(outcome.is_err());
        assert_eq!(previous_calls, 1);
    }

    fn error_lines(text: &str) -> Vec<&str> {
        text.lines().filter(|line| line.contains("ERROR")).collect()
    }

    #[test]
    fn a_failing_run_is_logged_once_notified_once_and_returned() {
        let dir = TempDir::new("failing-run");
        let (file, subscriber) = diagnostics_writer(&dir);
        let mut notices = Vec::new();

        let outcome = tracing::subscriber::with_default(subscriber, || {
            supervise(
                Some(Path::new("/state/rappel/rappel.log")),
                || Err("no OpenGL context"),
                |text| notices.push(text.to_owned()),
            )
        });

        assert_eq!(outcome, Err("no OpenGL context"));
        assert_eq!(
            notices,
            ["Rappel ran into a problem and has to close.\n\n\
              Details were saved to:\n\
              /state/rappel/rappel.log"]
        );
        let text = fs::read_to_string(&file).unwrap();
        let errors = error_lines(&text);
        assert_eq!(errors.len(), 1, "{text}");
        assert!(
            errors[0].ends_with("rappel stopped: no OpenGL context"),
            "{text}"
        );
    }

    #[test]
    fn without_a_log_a_failing_run_shows_the_error() {
        let dir = TempDir::new("failing-run-without-log");
        let (_file, subscriber) = diagnostics_writer(&dir);
        let mut notices = Vec::new();

        let outcome = tracing::subscriber::with_default(subscriber, || {
            supervise(
                None,
                || Err("no OpenGL context"),
                |text| notices.push(text.to_owned()),
            )
        });

        assert_eq!(outcome, Err("no OpenGL context"));
        assert_eq!(
            notices,
            ["Rappel ran into a problem and has to close.\n\n\
              Details could not be saved:\n\
              no OpenGL context"]
        );
    }

    /// Supervises an app run that must panic, returning the resumed payload
    /// and the notices.
    fn supervise_panicking(
        available_log: Option<&Path>,
        app: impl FnOnce(),
    ) -> (Box<dyn Any + Send>, Vec<String>) {
        let mut notices = Vec::new();
        let payload = catch_unwind(AssertUnwindSafe(|| {
            supervise::<&str>(
                available_log,
                || {
                    app();
                    Ok(())
                },
                |text| notices.push(text.to_owned()),
            )
        }))
        .expect_err("the panic is resumed");
        (payload, notices)
    }

    #[test]
    fn a_panicking_run_is_logged_once_notified_once_and_resumed() {
        let dir = TempDir::new("panicking-run");
        let (file, subscriber) = diagnostics_writer(&dir);

        let (payload, notices) = with_panic_hook(|| {
            tracing::subscriber::with_default(subscriber, || {
                supervise_panicking(Some(Path::new("/state/rappel/rappel.log")), || {
                    panic!("synthetic panic payload")
                })
            })
        });

        assert_eq!(
            payload.downcast_ref::<&'static str>(),
            Some(&"synthetic panic payload")
        );
        assert_eq!(
            notices,
            ["Rappel ran into a problem and has to close.\n\n\
              Details were saved to:\n\
              /state/rappel/rappel.log"]
        );
        let text = fs::read_to_string(&file).unwrap();
        let errors = error_lines(&text);
        assert_eq!(errors.len(), 1, "{text}");
        assert!(errors[0].contains("synthetic panic payload"), "{text}");
    }

    #[test]
    fn without_a_log_a_panicking_run_shows_the_message_and_location() {
        let mut line = 0;

        let (_, notices) = with_panic_hook(|| {
            supervise_panicking(None, || {
                line = line!() + 1;
                panic!("synthetic panic payload");
            })
        });

        assert_eq!(
            notices,
            [format!(
                "Rappel ran into a problem and has to close.\n\n\
                 Details could not be saved:\n\
                 synthetic panic payload ({}:{line}:17)",
                file!()
            )]
        );
    }

    #[test]
    fn a_runtime_panic_message_is_withheld_from_the_notice_and_the_log() {
        let dir = TempDir::new("notice-withheld");
        let (file, subscriber) = diagnostics_writer(&dir);
        let copied = String::from("copied secret");

        let (with_log, without_log) = with_panic_hook(|| {
            tracing::subscriber::with_default(subscriber, || {
                let (_, with_log) =
                    supervise_panicking(Some(Path::new("/state/rappel/rappel.log")), || {
                        panic!("cannot use {copied}")
                    });
                let (_, without_log) = supervise_panicking(None, || panic!("cannot use {copied}"));
                (with_log, without_log)
            })
        });

        assert_eq!(
            with_log,
            ["Rappel ran into a problem and has to close.\n\n\
              Details were saved to:\n\
              /state/rappel/rappel.log"]
        );
        assert_eq!(without_log.len(), 1);
        assert!(
            without_log[0].starts_with(
                "Rappel ran into a problem and has to close.\n\n\
                 Details could not be saved:\n\
                 panic message withheld ("
            ),
            "{without_log:?}"
        );
        assert!(!without_log[0].contains("copied secret"), "{without_log:?}");
        let text = fs::read_to_string(&file).unwrap();
        assert_eq!(error_lines(&text).len(), 2, "{text}");
        assert!(!text.contains("copied secret"), "{text}");
    }

    #[test]
    fn a_payload_that_skipped_the_hook_ignores_an_earlier_panic() {
        let (_, notices) = with_panic_hook(|| {
            let earlier = catch_unwind(|| panic!("earlier panic"));
            assert!(earlier.is_err());
            supervise_panicking(None, || {
                resume_unwind(Box::new(String::from("copied secret")))
            })
        });

        assert_eq!(
            notices,
            ["Rappel ran into a problem and has to close.\n\n\
              Details could not be saved:\n\
              panic message withheld"]
        );
    }

    #[test]
    fn the_notice_appears_after_the_app_run_has_unwound() {
        struct Cleanup<'a>(&'a RefCell<Vec<&'static str>>);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().push("cleanup");
            }
        }
        let steps = RefCell::new(Vec::new());

        let outcome = with_panic_hook(|| {
            catch_unwind(AssertUnwindSafe(|| {
                supervise::<&str>(
                    None,
                    || {
                        let _cleanup = Cleanup(&steps);
                        panic!("synthetic panic payload");
                    },
                    |_| steps.borrow_mut().push("notice"),
                )
            }))
        });

        assert!(outcome.is_err());
        assert_eq!(steps.into_inner(), ["cleanup", "notice"]);
    }

    #[test]
    fn a_background_panic_during_a_successful_run_notifies_nothing() {
        let mut notices = Vec::new();

        let outcome = with_panic_hook(|| {
            supervise::<&str>(
                None,
                || {
                    let background = std::thread::spawn(|| panic!("background panic"));
                    assert!(background.join().is_err());
                    Ok(())
                },
                |text| notices.push(text.to_owned()),
            )
        });

        assert_eq!(outcome, Ok(()));
        assert!(notices.is_empty(), "{notices:?}");
    }

    #[test]
    fn a_background_panic_does_not_supply_the_notice_text() {
        let (_, notices) = with_panic_hook(|| {
            supervise_panicking(None, || {
                let background = std::thread::spawn(|| panic!("background panic"));
                assert!(background.join().is_err());
                resume_unwind(Box::new("main thread panic"))
            })
        });

        assert_eq!(
            notices,
            ["Rappel ran into a problem and has to close.\n\n\
              Details could not be saved:\n\
              main thread panic"]
        );
    }

    #[test]
    fn a_successful_run_logs_and_notifies_nothing() {
        let dir = TempDir::new("successful-run");
        let (file, subscriber) = diagnostics_writer(&dir);
        let mut notices = Vec::new();

        let outcome = tracing::subscriber::with_default(subscriber, || {
            supervise::<&str>(
                Some(Path::new("/state/rappel/rappel.log")),
                || Ok(()),
                |text| notices.push(text.to_owned()),
            )
        });

        assert_eq!(outcome, Ok(()));
        assert!(notices.is_empty(), "{notices:?}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "");
    }
}
