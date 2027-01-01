#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use rappel_core::{Bundle, ContentFingerprint, RecencyTime, SettingsStore};

/// The fingerprint a capture of `bundle` carries, folded from its components in
/// any order.
pub(crate) fn fingerprint_of(bundle: &Bundle) -> ContentFingerprint {
    let mut builder = ContentFingerprint::builder();
    for representation in bundle.iter() {
        match (
            representation.bytes(),
            representation.is_process_local_reference(),
        ) {
            (Some(bytes), true) => {
                builder.block_reference(representation.format_id(), bytes);
            }
            (Some(bytes), false) => {
                builder.block(representation.format_id(), bytes);
            }
            (None, true) => {
                builder.unread_reference(representation.format_id(), representation.size());
            }
            (None, false) => {
                builder.unread(representation.format_id(), representation.size());
            }
        }
    }
    builder.finish()
}

pub(crate) fn at(seconds: u64) -> RecencyTime {
    RecencyTime::new(Duration::from_secs(seconds))
}

pub(crate) fn store_in(dir: &Path) -> SettingsStore {
    SettingsStore::at(dir.join("settings.toml"))
}
