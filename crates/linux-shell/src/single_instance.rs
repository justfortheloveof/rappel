//! Single-instance guard backed by a non-blocking `flock` on a lock file.
//!
//! The lock file is kept after exit and never unlinked, truncated, or written:
//! lock ownership lives in the kernel and is released when the file descriptor
//! closes, including on crashes and force-kills.

use std::ffi::OsStr;
use std::fmt;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const OPEN_ACTION: &str = "single-instance lock file could not be opened";
const LOCK_ACTION: &str = "single-instance lock could not be acquired";
const RESOLVE_ACTION: &str = "single-instance lock directory could not be resolved";
const CREATE_DIR_ACTION: &str = "single-instance lock directory could not be created";

/// Holds the locked file descriptor for the process lifetime.
pub struct SingleInstanceGuard {
    _file: File,
}

/// Outcome of attempting to acquire the single-instance guard.
pub enum GuardAcquisition {
    Acquired(SingleInstanceGuard),
    AlreadyRunning,
    Failed(SingleInstanceError),
}

/// A content-free guard acquisition failure.
#[derive(Debug)]
pub struct SingleInstanceError {
    action: &'static str,
    source: io::Error,
}

impl SingleInstanceError {
    fn new(action: &'static str, source: io::Error) -> Self {
        Self { action, source }
    }
}

impl fmt::Display for SingleInstanceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.action, self.source)
    }
}

impl std::error::Error for SingleInstanceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// Acquires the production single-instance guard.
pub fn acquire() -> GuardAcquisition {
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
    let state_home = std::env::var_os("XDG_STATE_HOME");
    let home = std::env::var_os("HOME");
    acquire_with(
        runtime_dir.as_deref(),
        state_home.as_deref(),
        home.as_deref(),
    )
}

fn acquire_with(
    runtime_dir: Option<&OsStr>,
    state_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> GuardAcquisition {
    if let Some(runtime_root) = usable_directory(runtime_dir) {
        match acquire_at(&runtime_root.join("rappel.lock")) {
            GuardAcquisition::Failed(_) => {}
            outcome => return outcome,
        }
    }

    let Some(state_root) = fallback_root(state_home, home) else {
        return GuardAcquisition::Failed(SingleInstanceError::new(
            RESOLVE_ACTION,
            io::Error::new(io::ErrorKind::NotFound, "no runtime or state directory"),
        ));
    };

    let lock_dir = state_root.join("rappel");
    if let Err(source) = DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&lock_dir)
    {
        return GuardAcquisition::Failed(SingleInstanceError::new(CREATE_DIR_ACTION, source));
    }

    acquire_at(&lock_dir.join("single-instance.lock"))
}

fn usable_directory(value: Option<&OsStr>) -> Option<PathBuf> {
    let value = value?;
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

fn fallback_root(state_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    usable_directory(state_home)
        .or_else(|| usable_directory(home).map(|home| home.join(".local/state")))
}

/// Locks exactly `path`, creating no parent directories.
pub fn acquire_at(path: &Path) -> GuardAcquisition {
    let file = match OpenOptions::new()
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    {
        Ok(file) => file,
        Err(source) => {
            return GuardAcquisition::Failed(SingleInstanceError::new(OPEN_ACTION, source));
        }
    };

    // SAFETY: `file` owns a valid descriptor for the duration of the call.
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result == 0 {
        return GuardAcquisition::Acquired(SingleInstanceGuard { _file: file });
    }

    let source = io::Error::last_os_error();
    drop(file);
    if source.raw_os_error() == Some(libc::EWOULDBLOCK) {
        GuardAcquisition::AlreadyRunning
    } else {
        GuardAcquisition::Failed(SingleInstanceError::new(LOCK_ACTION, source))
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::ffi::OsStr;
    use std::fs;
    use std::os::unix::fs::{MetadataExt, symlink};

    use tempfile::tempdir;

    use super::{GuardAcquisition, SingleInstanceError, acquire_at, acquire_with};

    fn failed(outcome: GuardAcquisition) -> SingleInstanceError {
        match outcome {
            GuardAcquisition::Failed(error) => error,
            GuardAcquisition::Acquired(_) => panic!("expected Failed, acquired the guard"),
            GuardAcquisition::AlreadyRunning => panic!("expected Failed, already running"),
        }
    }

    fn assert_display_starts_with(error: &SingleInstanceError, action: &str) {
        let message = error.to_string();
        let expected = format!("{action}: ");
        assert!(message.starts_with(&expected), "{message}");
        assert!(error.source().is_some());
    }

    #[test]
    fn acquiring_a_free_path_succeeds() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("rappel.lock");

        assert!(matches!(acquire_at(&path), GuardAcquisition::Acquired(_)));
    }

    #[test]
    fn contention_is_already_running_and_drop_releases_the_lock() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("rappel.lock");

        let first = acquire_at(&path);
        assert!(matches!(first, GuardAcquisition::Acquired(_)));
        assert!(matches!(
            acquire_at(&path),
            GuardAcquisition::AlreadyRunning
        ));

        drop(first);

        assert!(matches!(acquire_at(&path), GuardAcquisition::Acquired(_)));
    }

    #[test]
    fn the_lock_file_is_owner_only() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("rappel.lock");

        let guard = acquire_at(&path);
        assert!(matches!(guard, GuardAcquisition::Acquired(_)));

        let mode = fs::metadata(&path).expect("lock metadata").mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn an_existing_lock_file_is_neither_truncated_nor_written() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("rappel.lock");
        let original = b"existing lock content";
        fs::write(&path, original).expect("pre-write lock file");

        let guard = acquire_at(&path);
        assert!(matches!(guard, GuardAcquisition::Acquired(_)));
        drop(guard);

        assert_eq!(fs::read(&path).expect("read lock file"), original);
    }

    #[test]
    fn a_symlink_lock_path_is_rejected() {
        let dir = tempdir().expect("temp dir");
        let target = dir.path().join("target");
        let path = dir.path().join("rappel.lock");
        let original = b"symlink target content";
        fs::write(&target, original).expect("write symlink target");
        symlink(&target, &path).expect("create symlink");

        let error = failed(acquire_at(&path));

        assert_display_starts_with(&error, "single-instance lock file could not be opened");
        assert_eq!(fs::read(&target).expect("read symlink target"), original);
    }

    #[test]
    fn a_missing_parent_directory_fails() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("missing").join("rappel.lock");

        let error = failed(acquire_at(&path));

        assert_display_starts_with(&error, "single-instance lock file could not be opened");
    }

    #[test]
    fn acquire_with_prefers_the_runtime_directory() {
        let dir = tempdir().expect("temp dir");
        let runtime = dir.path().join("runtime");
        let state_home = dir.path().join("state");
        fs::create_dir_all(&runtime).expect("create runtime dir");
        fs::create_dir_all(&state_home).expect("create state home");

        let outcome = acquire_with(
            Some(runtime.as_os_str()),
            Some(state_home.as_os_str()),
            None,
        );

        assert!(matches!(outcome, GuardAcquisition::Acquired(_)));
        assert!(runtime.join("rappel.lock").exists());
        assert!(!state_home.join("rappel").exists());
    }

    #[test]
    fn acquire_with_skips_empty_relative_or_absent_runtime_dir() {
        let runtime_dirs = [Some(OsStr::new("")), Some(OsStr::new("relative")), None];

        for runtime_dir in runtime_dirs {
            let dir = tempdir().expect("temp dir");
            let state_home = dir.path().join("state");

            let outcome = acquire_with(runtime_dir, Some(state_home.as_os_str()), None);

            assert!(matches!(outcome, GuardAcquisition::Acquired(_)));
            assert!(state_home.join("rappel/single-instance.lock").exists());
        }
    }

    #[test]
    fn acquire_with_uses_xdg_state_home_then_home_local_state() {
        let dir = tempdir().expect("temp dir");
        let state_home = dir.path().join("state");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("create home");

        let outcome = acquire_with(None, Some(state_home.as_os_str()), Some(home.as_os_str()));

        assert!(matches!(outcome, GuardAcquisition::Acquired(_)));
        let state_lock = state_home.join("rappel/single-instance.lock");
        assert!(state_lock.exists());
        let state_lock_dir_mode = fs::metadata(state_home.join("rappel"))
            .expect("state lock directory metadata")
            .mode()
            & 0o777;
        assert_eq!(state_lock_dir_mode, 0o700);
        assert!(
            !home
                .join(".local/state/rappel/single-instance.lock")
                .exists()
        );
        drop(outcome);

        for state_home in [None, Some(OsStr::new("")), Some(OsStr::new("relative"))] {
            let dir = tempdir().expect("temp dir");
            let home = dir.path().join("home");
            fs::create_dir_all(&home).expect("create home");

            let outcome = acquire_with(None, state_home, Some(home.as_os_str()));

            assert!(matches!(outcome, GuardAcquisition::Acquired(_)));
            assert!(
                home.join(".local/state/rappel/single-instance.lock")
                    .exists()
            );
            let lock_dir_mode = fs::metadata(home.join(".local/state/rappel"))
                .expect("home lock directory metadata")
                .mode()
                & 0o777;
            assert_eq!(lock_dir_mode, 0o700);
        }
    }

    #[test]
    fn an_unusable_runtime_dir_falls_back_once() {
        for runtime_is_file in [false, true] {
            let dir = tempdir().expect("temp dir");
            let runtime = dir.path().join("runtime");
            if runtime_is_file {
                fs::write(&runtime, b"not a directory").expect("write runtime file");
            }
            let state_home = dir.path().join("state");

            let outcome = acquire_with(
                Some(runtime.as_os_str()),
                Some(state_home.as_os_str()),
                None,
            );

            assert!(matches!(outcome, GuardAcquisition::Acquired(_)));
            assert!(state_home.join("rappel/single-instance.lock").exists());
            assert!(!runtime.join("rappel.lock").exists());
        }
    }

    #[test]
    fn contention_in_the_runtime_dir_never_falls_back() {
        let dir = tempdir().expect("temp dir");
        let runtime = dir.path().join("runtime");
        let state_home = dir.path().join("state");
        fs::create_dir_all(&runtime).expect("create runtime dir");

        let held = acquire_at(&runtime.join("rappel.lock"));
        assert!(matches!(held, GuardAcquisition::Acquired(_)));

        let outcome = acquire_with(
            Some(runtime.as_os_str()),
            Some(state_home.as_os_str()),
            None,
        );

        assert!(matches!(outcome, GuardAcquisition::AlreadyRunning));
        assert!(!state_home.join("rappel").exists());
    }

    #[test]
    fn no_resolvable_fallback_root_fails() {
        let cases = [
            (None, None),
            (Some(OsStr::new("")), Some(OsStr::new(""))),
            (Some(OsStr::new("relative")), Some(OsStr::new("relative"))),
        ];

        for (state_home, home) in cases {
            let error = failed(acquire_with(None, state_home, home));

            assert_display_starts_with(
                &error,
                "single-instance lock directory could not be resolved",
            );
            assert!(
                error.to_string().contains("no runtime or state directory"),
                "{error}"
            );
        }
    }

    #[test]
    fn a_fallback_directory_creation_failure_fails() {
        let dir = tempdir().expect("temp dir");
        let state_home = dir.path().join("state");
        fs::create_dir_all(&state_home).expect("create state home");
        fs::write(state_home.join("rappel"), b"not a directory").expect("write blocker file");

        let error = failed(acquire_with(None, Some(state_home.as_os_str()), None));

        assert_display_starts_with(
            &error,
            "single-instance lock directory could not be created",
        );
    }
}
