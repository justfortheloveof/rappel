//! Where the persisted files live: the settings file and the diagnostics file,
//! resolved once at startup, and the name the previous diagnostics file takes.

use std::path::{Path, PathBuf};

const APP_FOLDER: &str = "rappel";
const SETTINGS_FILE: &str = "settings.toml";
pub const DIAGNOSTICS_FILE: &str = "rappel.log";
pub const PREVIOUS_DIAGNOSTICS_FILE: &str = "rappel.previous.log";

/// Both data-file paths, resolved together so they cannot drift apart.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DataPaths {
    settings: PathBuf,
    diagnostics: PathBuf,
}

impl DataPaths {
    pub fn settings(&self) -> &Path {
        &self.settings
    }

    pub fn diagnostics(&self) -> &Path {
        &self.diagnostics
    }
}

/// The only platform-specific part: maps the real user directories onto the
/// pure rules. `None` when the user directories cannot be resolved.
pub fn from_user_directories() -> Option<DataPaths> {
    let base = directories::BaseDirs::new()?;
    Some(resolve(
        base.config_local_dir(),
        base.data_local_dir(),
        base.state_dir(),
    ))
}

/// Settings live under the config-local root; diagnostics live under the
/// state root when one exists and otherwise under the local-data root.
pub(crate) fn resolve(
    config_local_root: &Path,
    data_local_root: &Path,
    state_root: Option<&Path>,
) -> DataPaths {
    let diagnostics_root = state_root.unwrap_or(data_local_root);
    DataPaths {
        settings: config_local_root.join(APP_FOLDER).join(SETTINGS_FILE),
        diagnostics: diagnostics_root.join(APP_FOLDER).join(DIAGNOSTICS_FILE),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::resolve;

    #[test]
    fn linux_shaped_roots_split_config_and_state() {
        let paths = resolve(
            Path::new("/home/u/.config"),
            Path::new("/home/u/.local/share"),
            Some(Path::new("/home/u/.local/state")),
        );

        assert_eq!(
            paths.settings(),
            Path::new("/home/u/.config/rappel/settings.toml")
        );
        assert_eq!(
            paths.diagnostics(),
            Path::new("/home/u/.local/state/rappel/rappel.log")
        );
    }

    #[test]
    fn windows_shaped_roots_place_both_files_under_local_data() {
        // Windows shapes the roots as config == data with no state root; the
        // literal roots stand in for `%LOCALAPPDATA%` on any host.
        let local_app_data = Path::new("/C/Users/u/AppData/Local");
        let paths = resolve(local_app_data, local_app_data, None);

        assert_eq!(
            paths.settings(),
            Path::new("/C/Users/u/AppData/Local/rappel/settings.toml")
        );
        assert_eq!(
            paths.diagnostics(),
            Path::new("/C/Users/u/AppData/Local/rappel/rappel.log")
        );
    }
}
