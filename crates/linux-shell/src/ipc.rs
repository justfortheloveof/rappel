//! Pure Hyprland IPC message formatting and reply parsing.
//!
//! No socket types cross this boundary: the platform adapter sends the
//! formatted commands and hands the raw replies back, and this module only
//! formats and parses. The literal strings follow the Hyprland wire protocol:
//! one request per connection, the window selector is everything after the
//! last comma of a move command.

use std::path::PathBuf;

use crate::ShellError;

/// Hyprland IPC availability, judged from the environment: the instance
/// signature and the runtime dir together yield the socket path. Absent means
/// hide and summon degrade to no-ops and the window stays visible.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum IpcAvailability {
    /// The Hyprland command socket path, ready to connect.
    Available { socket_path: PathBuf },
    /// The environment carries no Hyprland session.
    Absent,
}

impl IpcAvailability {
    /// The pure gate: both values must be present and non-empty. The socket
    /// lives at `$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock`.
    pub(crate) fn from_values(signature: Option<&str>, runtime_dir: Option<&str>) -> Self {
        match (signature, runtime_dir) {
            (Some(signature), Some(runtime_dir))
                if !signature.is_empty() && !runtime_dir.is_empty() =>
            {
                IpcAvailability::Available {
                    socket_path: PathBuf::from(runtime_dir)
                        .join("hypr")
                        .join(signature)
                        .join(".socket.sock"),
                }
            }
            _ => IpcAvailability::Absent,
        }
    }
}

/// The hide command: a silent move of this process's window into the
/// dedicated special workspace. Silent means the window leaves without
/// following it — focus stays with the user's current window. The `pid:`
/// selector is the targeting form that ships; `class:^Rappel$` is an
/// alternative selector form.
pub(crate) fn hide_command(pid: u32) -> String {
    format!("movetoworkspacesilent special:rappel,pid:{pid}")
}

/// The query that reads the currently active workspace as JSON; the `j/`
/// prefix asks for the JSON output form.
pub(crate) fn active_workspace_query() -> String {
    "j/activeworkspace".to_owned()
}

/// The summon move: a non-silent move back onto the active workspace, which
/// moves, changes workspace, focuses the window and warps the cursor in one
/// command. Never a focus-only summon: focusing a special-workspace window
/// would summon the special workspace itself.
pub(crate) fn summon_move_command(workspace_id: u32, pid: u32) -> String {
    format!("dispatch movetoworkspace {workspace_id},pid:{pid}")
}

/// Parses the `id` field out of a `j/activeworkspace` reply. The key must be
/// quoted and followed by a colon, and JSON escaping keeps `"id":` out of
/// every string value, so a workspace named `id` is never mistaken for the
/// key. A reply without a numeric `id` is an error: summoning onto the wrong
/// workspace is worse than not summoning.
pub(crate) fn parse_active_workspace_id(reply: &str) -> Result<u32, ShellError> {
    let workspace_id = find_id_value(reply).and_then(|value| leading_digits(value).parse().ok());
    match workspace_id {
        Some(workspace_id) => Ok(workspace_id),
        None => Err(ShellError::Ipc(format!(
            "the active workspace reply is malformed: {reply:?}"
        ))),
    }
}

/// Finds the text following the `"id":` key. Occurrences of `"id"` that are
/// not followed by a colon are string values, not keys, and are skipped.
fn find_id_value(reply: &str) -> Option<&str> {
    const KEY: &str = "\"id\"";
    let mut rest = reply;
    while let Some(offset) = rest.find(KEY) {
        rest = &rest[offset + KEY.len()..];
        let Some(after_colon) = rest.trim_start().strip_prefix(':') else {
            continue;
        };
        return Some(after_colon.trim_start());
    }
    None
}

/// The leading run of ASCII digits of a value; empty when the value does not
/// start with a digit (a negative number, a string, garbage).
fn leading_digits(value: &str) -> &str {
    let end = value
        .char_indices()
        .find(|(_, character)| !character.is_ascii_digit())
        .map_or(value.len(), |(index, _)| index);
    &value[..end]
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        IpcAvailability, active_workspace_query, hide_command, parse_active_workspace_id,
        summon_move_command,
    };

    #[test]
    fn the_hide_command_is_a_silent_move_to_the_dedicated_special_workspace() {
        assert_eq!(
            hide_command(4242),
            "movetoworkspacesilent special:rappel,pid:4242"
        );
    }

    #[test]
    fn the_active_workspace_query_asks_for_json_output() {
        assert_eq!(active_workspace_query(), "j/activeworkspace");
    }

    #[test]
    fn the_summon_move_returns_the_window_to_the_active_workspace_in_one_command() {
        assert_eq!(
            summon_move_command(3, 4242),
            "dispatch movetoworkspace 3,pid:4242"
        );
    }

    #[test]
    fn the_workspace_id_is_parsed_out_of_a_well_formed_reply() {
        let reply = r#"{"id":5,"name":"5","monitor":"eDP-1","windows":3,"hasfullwindow":true}"#;
        assert_eq!(parse_active_workspace_id(reply), Ok(5));
    }

    #[test]
    fn the_workspace_id_is_parsed_with_any_spacing_or_key_order() {
        assert_eq!(
            parse_active_workspace_id(r#"{"name":"2", "id" : 2}"#),
            Ok(2)
        );
    }

    #[test]
    fn a_malformed_workspace_reply_is_an_error() {
        for reply in [
            "",
            "not json",
            "{}",
            r#"{"name":"5"}"#,
            r#"{"id":"five"}"#,
            r#"{"id":-1}"#,
            r#"{"id":99999999999999999999999}"#,
        ] {
            assert!(parse_active_workspace_id(reply).is_err(), "{reply:?}");
        }
    }

    #[test]
    fn a_workspace_name_that_looks_like_the_id_key_is_not_mistaken_for_it() {
        // The `id` key must be followed by a colon; a `"id"` string value is not.
        assert_eq!(parse_active_workspace_id(r#"{"id":7,"name":"id"}"#), Ok(7));
        assert!(parse_active_workspace_id(r#"{"name":"id"}"#).is_err());
    }

    #[test]
    fn the_socket_path_is_built_from_the_runtime_dir_and_the_instance_signature() {
        assert_eq!(
            IpcAvailability::from_values(Some("abc123"), Some("/run/user/1000")),
            IpcAvailability::Available {
                socket_path: Path::new("/run/user/1000/hypr/abc123/.socket.sock").to_path_buf(),
            }
        );
    }

    #[test]
    fn a_missing_instance_signature_or_runtime_dir_makes_the_gate_absent() {
        assert_eq!(
            IpcAvailability::from_values(None, Some("/run/user/1000")),
            IpcAvailability::Absent
        );
        assert_eq!(
            IpcAvailability::from_values(Some("abc123"), None),
            IpcAvailability::Absent
        );
        assert_eq!(
            IpcAvailability::from_values(None, None),
            IpcAvailability::Absent
        );
    }

    #[test]
    fn an_empty_instance_signature_or_runtime_dir_makes_the_gate_absent() {
        assert_eq!(
            IpcAvailability::from_values(Some(""), Some("/run/user/1000")),
            IpcAvailability::Absent
        );
        assert_eq!(
            IpcAvailability::from_values(Some("abc123"), Some("")),
            IpcAvailability::Absent
        );
    }
}
