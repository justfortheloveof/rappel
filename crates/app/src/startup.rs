//! Process startup: the diagnostics file and subscriber, and the panic hook
//! that reports through them.

use std::fs::{self, OpenOptions};
use std::path::Path;

/// Creates and clears the diagnostics file, then builds the ERROR-only
/// subscriber that writes it.
///
/// `tracing-appender` 0.2.5 opens with append+create and cannot truncate, so
/// the file is cleared here before the rolling writer opens it. Returns `None`
/// when the path has no parent or file name, or when the file cannot be
/// created or truncated.
pub fn open_diagnostics_subscriber(path: &Path) -> Option<impl tracing::Subscriber + use<>> {
    let root = path.parent()?;
    let file_name = path.file_name()?;
    fs::create_dir_all(root).ok()?;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .ok()?;
    let writer = tracing_appender::rolling::never(root, file_name);
    Some(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::ERROR)
            .with_ansi(false)
            .with_writer(writer)
            .finish(),
    )
}

/// There is no single-instance guard: a second launch truncates the file held
/// open by the first process, and both append to it.
pub fn install_diagnostics(path: &Path) {
    let Some(subscriber) = open_diagnostics_subscriber(path) else {
        return;
    };
    // Startup installs the only global subscriber; leave a pre-existing one
    // (for example a test harness's) untouched.
    let _ = tracing::subscriber::set_global_default(subscriber);
}

/// Panic details go through the active subscriber so a console-detached build
/// still records them; with no subscriber the event is dropped.
///
/// Only a fixed `&'static str` message is recorded. A message built at runtime
/// can quote clipboard content, as a failed string slice does, so it is
/// withheld and the location and backtrace identify the panic instead.
fn report_panic(info: &std::panic::PanicHookInfo<'_>) {
    let payload = info.payload();
    let message = if let Some(fixed) = payload.downcast_ref::<&'static str>() {
        *fixed
    } else if payload.is::<String>() {
        "panic message withheld"
    } else {
        "panic with a non-string payload"
    };
    let location = info.location();
    let file = location.map_or("unknown", |location| location.file());
    let line = location.map_or(0, |location| location.line());
    let column = location.map_or(0, |location| location.column());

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
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report_panic(info);
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard};

    use super::{install_panic_hook, open_diagnostics_subscriber};
    use crate::diagnostics_fixture::{TempDir, diagnostics_writer};
    use crate::paths::DIAGNOSTICS_FILE;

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
}
