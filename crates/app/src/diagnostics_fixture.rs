use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use super::paths::DIAGNOSTICS_FILE;
use super::startup::open_diagnostics_subscriber;

pub(crate) struct TempDir(pub(crate) PathBuf);

impl TempDir {
    pub(crate) fn new(test: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "rappel-diagnostics-{}-{test}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub(crate) fn diagnostics_path(&self) -> PathBuf {
        self.0.join(DIAGNOSTICS_FILE)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn diagnostics_writer(dir: &TempDir) -> (PathBuf, impl tracing::Subscriber) {
    let file = dir.diagnostics_path();
    let subscriber = open_diagnostics_subscriber(&file).expect("diagnostics file ready");
    (file, subscriber)
}
