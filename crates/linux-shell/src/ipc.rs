//! Pure Hyprland IPC message formatting and reply parsing.
//!
//! No socket types cross this boundary: the platform adapter sends the
//! formatted commands and hands the raw replies back, and this module only
//! formats and parses. The literal strings follow the Hyprland wire protocol:
//! one request per connection, and a window move travels as a
//! `dispatch hl.dsp.window.move({ ... })` command whose arguments are a Lua
//! table.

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
/// dedicated special workspace — a `hl.dsp.window.move` dispatch with
/// `follow = false`, so the window leaves without following it and focus
/// stays with the user's current window. The `pid:` selector is the
/// targeting form that ships; `class:^Rappel$` is an alternative selector
/// form.
pub(crate) fn hide_command(pid: u32) -> String {
    format!(
        r#"dispatch hl.dsp.window.move({{ workspace = "special:rappel", follow = false, window = "pid:{pid}" }})"#
    )
}

/// The query that reads the currently active workspace as JSON; the `j/`
/// prefix asks for the JSON output form.
pub(crate) fn active_workspace_query() -> String {
    "j/activeworkspace".to_owned()
}

/// The query that reads the currently active window as JSON; the `j/` prefix
/// asks for the JSON output form. Its `pid` answers "is the app's window the
/// active window": the confirmation compares the pid against this process's,
/// the same window identity the move commands select with.
pub(crate) fn active_window_query() -> String {
    "j/activewindow".to_owned()
}

/// The summon move: a `hl.dsp.window.move` dispatch back onto the active
/// workspace, given as a bare integer id. No `follow` key is sent — follow
/// defaults on — so the one command moves, changes workspace, focuses the
/// window and warps the cursor. Never a focus-only summon: focusing a
/// special-workspace window would summon the special workspace itself.
pub(crate) fn summon_move_command(workspace_id: u32, pid: u32) -> String {
    format!(
        r#"dispatch hl.dsp.window.move({{ workspace = {workspace_id}, window = "pid:{pid}" }})"#
    )
}

/// Judges a move dispatch reply: the Hyprland server answers an accepted
/// dispatch with exactly `ok`, possibly surrounded by whitespace; anything
/// else means the move was rejected.
pub(crate) fn judge_move_reply(reply: &str) -> Result<(), ShellError> {
    if reply.trim() == "ok" {
        Ok(())
    } else {
        Err(ShellError::Ipc(format!(
            "the compositor rejected the move: {reply:?}"
        )))
    }
}

/// Parses the `id` field out of a `j/activeworkspace` reply. The key must be
/// quoted and followed by a colon, and JSON escaping keeps `"id":` out of
/// every string value, so a workspace named `id` is never mistaken for the
/// key. A reply without a numeric `id` is an error: summoning onto the wrong
/// workspace is worse than not summoning.
pub(crate) fn parse_active_workspace_id(reply: &str) -> Result<u32, ShellError> {
    let workspace_id =
        find_value_after_key(reply, "\"id\"").and_then(|value| leading_digits(value).parse().ok());
    match workspace_id {
        Some(workspace_id) => Ok(workspace_id),
        None => Err(ShellError::Ipc(format!(
            "the active workspace reply is malformed: {reply:?}"
        ))),
    }
}

/// Parses the `pid` field out of a `j/activewindow` reply, with the same key
/// rules as [`parse_active_workspace_id`]: the key must be quoted and followed
/// by a colon, and JSON escaping keeps `"pid":` out of every string value, so
/// a window titled `pid` is never mistaken for the key. A reply without a
/// numeric `pid` is an error: a confirmation that cannot answer fails open
/// rather than guessing.
pub(crate) fn parse_active_window_pid(reply: &str) -> Result<u32, ShellError> {
    let window_pid =
        find_value_after_key(reply, "\"pid\"").and_then(|value| leading_digits(value).parse().ok());
    match window_pid {
        Some(window_pid) => Ok(window_pid),
        None => Err(ShellError::Ipc(format!(
            "the active window reply is malformed: {reply:?}"
        ))),
    }
}

/// Finds the text following a quoted JSON `key` that is followed by a colon.
/// Occurrences of the key that are not followed by a colon are string values,
/// not keys, and are skipped. The returned text is borrowed from `reply`.
fn find_value_after_key<'a>(reply: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = reply;
    while let Some(offset) = rest.find(key) {
        rest = &rest[offset + key.len()..];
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

    use crate::ShellError;

    use super::{
        IpcAvailability, active_window_query, active_workspace_query, hide_command,
        judge_move_reply, parse_active_window_pid, parse_active_workspace_id, summon_move_command,
    };

    #[test]
    fn the_hide_command_is_a_silent_move_to_the_dedicated_special_workspace() {
        assert_eq!(
            hide_command(4242),
            r#"dispatch hl.dsp.window.move({ workspace = "special:rappel", follow = false, window = "pid:4242" })"#
        );
    }

    #[test]
    fn the_active_workspace_query_asks_for_json_output() {
        assert_eq!(active_workspace_query(), "j/activeworkspace");
    }

    #[test]
    fn the_active_window_query_asks_for_json_output() {
        assert_eq!(active_window_query(), "j/activewindow");
    }

    #[test]
    fn the_active_window_pid_is_parsed_out_of_a_well_formed_reply() {
        let reply = r#"{"address":"0x559f78bb5a20","class":"com.example.App","pid":3554}"#;
        assert_eq!(parse_active_window_pid(reply), Ok(3554));
    }

    #[test]
    fn the_active_window_pid_is_parsed_with_any_spacing_or_key_order() {
        assert_eq!(
            parse_active_window_pid(r#"{"title":"x", "pid" : 42}"#),
            Ok(42)
        );
    }

    #[test]
    fn a_malformed_active_window_reply_is_an_error() {
        for reply in [
            "",
            "not json",
            "{}",
            r#"{"title":"x"}"#,
            r#"{"pid":"seven"}"#,
            r#"{"pid":-1}"#,
            r#"{"pid":99999999999999999999999}"#,
        ] {
            assert!(parse_active_window_pid(reply).is_err(), "{reply:?}");
        }
    }

    #[test]
    fn a_window_value_that_looks_like_the_pid_key_is_not_mistaken_for_it() {
        // The `pid` key must be followed by a colon; a `"pid"` string value —
        // a window titled `pid` — is not.
        assert_eq!(parse_active_window_pid(r#"{"title":"pid","pid":7}"#), Ok(7));
        assert!(parse_active_window_pid(r#"{"title":"pid"}"#).is_err());
    }

    #[test]
    fn the_summon_move_returns_the_window_to_the_active_workspace_in_one_command() {
        assert_eq!(
            summon_move_command(3, 4242),
            r#"dispatch hl.dsp.window.move({ workspace = 3, window = "pid:4242" })"#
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
    fn the_move_reply_is_accepted_only_when_it_is_ok() {
        for reply in ["ok", "ok\n", " ok "] {
            assert_eq!(judge_move_reply(reply), Ok(()), "{reply:?}");
        }
    }

    #[test]
    fn any_other_move_reply_is_an_error_carrying_the_raw_reply() {
        for reply in [
            "unknown request",
            "error: [string ...]: unexpected symbol near ')'",
        ] {
            assert!(
                matches!(judge_move_reply(reply), Err(ShellError::Ipc(message)) if message.contains(reply)),
                "{reply:?}"
            );
        }
        // An empty reply carries no text to match against, but is still a
        // rejection: only `ok` is ever success.
        assert!(judge_move_reply("").is_err());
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
