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

/// The dedicated special workspace this app owns: hide moves the window into
/// it, the monitors reply reports its state through this exact name, and the
/// event-socket lines announce it under this exact name.
const SPECIAL_WORKSPACE_NAME: &str = "special:rappel";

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
        r#"dispatch hl.dsp.window.move({{ workspace = "{SPECIAL_WORKSPACE_NAME}", follow = false, window = "pid:{pid}" }})"#
    )
}

/// The toggle-special dispatch: the one command that hides the window while
/// the user stands on the special workspace and returns focus to the previous
/// workspace, as verified on a live compositor. The argument is the bare
/// workspace name; the `special:` prefix is implied by the toggle.
pub(crate) fn toggle_special_command() -> String {
    r#"dispatch hl.dsp.workspace.toggle_special("rappel")"#.to_owned()
}

/// The query that reads every monitor as JSON; the `j/` prefix asks for the
/// JSON output form. The reply is a JSON array of monitor objects, each
/// carrying a `specialWorkspace` object that answers whether the dedicated
/// special workspace is open.
pub(crate) fn monitors_query() -> String {
    "j/monitors".to_owned()
}

/// Judges a `j/monitors` reply: whether the dedicated special workspace is
/// open, i.e. any monitor object carries a `specialWorkspace` whose `name` is
/// [`SPECIAL_WORKSPACE_NAME`]. The same key rules as [`find_value_after_key`]
/// guard every match: a quoted key must be followed by a colon, so a string
/// value never passes for a key. A reply that cannot be judged — malformed,
/// empty, missing the field — reports closed: the fail-safe that leaves the
/// caller to fall back to the plain move.
pub(crate) fn is_special_workspace_open(reply: &str) -> bool {
    const SPECIAL_WORKSPACE_KEY: &str = "\"specialWorkspace\"";
    const NAME_KEY: &str = "\"name\"";
    let quoted_name = format!("\"{SPECIAL_WORKSPACE_NAME}\"");
    let mut rest = reply;
    while let Some(offset) = rest.find(SPECIAL_WORKSPACE_KEY) {
        let after_key = &rest[offset + SPECIAL_WORKSPACE_KEY.len()..];
        rest = after_key;
        // The key must be followed by a colon; a `"specialWorkspace"` string
        // value is skipped, and the scan continues past it.
        let Some(after_colon) = after_key.trim_start().strip_prefix(':') else {
            continue;
        };
        // The name belongs to this monitor's object: the slice ends at the
        // next `specialWorkspace` key, or at the end of the reply.
        let object = match after_colon.find(SPECIAL_WORKSPACE_KEY) {
            Some(next) => &after_colon[..next],
            None => after_colon,
        };
        if find_value_after_key(object, NAME_KEY).is_some_and(|name| name.starts_with(&quoted_name))
        {
            return true;
        }
    }
    false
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

/// The special-workspace events worth classifying: the dedicated special
/// workspace becoming the active workspace (open), or ceasing to be (close).
/// The open form carries the workspace name; the close form carries empty id
/// and name fields.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SpecialEvent {
    /// The special workspace became active.
    Opened,
    /// The special workspace ceased to be active.
    Closed,
}

/// Classifies an event-socket line about the dedicated special workspace.
///
/// Only the four live-probe shapes qualify — the `activespecial` and its
/// `activespecialv2` twin, each in the open and the close form — and only
/// when the workspace named is [`SPECIAL_WORKSPACE_NAME`]; a special
/// workspace of another name is not this app's business. Everything else —
/// the `workspace`/`workspacev2` change events classified elsewhere, other
/// event prefixes, malformed lines — classifies as `None`. The open form is
/// recognized by the workspace name field; the close form by its empty id
/// field.
pub(crate) fn classify_special_event(line: &str) -> Option<SpecialEvent> {
    let (event, payload) = line.trim_end().split_once(">>")?;
    match event {
        // v1 open: `<name>,<monitor>`; v1 close: `,<monitor>`.
        "activespecial" => match payload.split(',').next() {
            Some(SPECIAL_WORKSPACE_NAME) => Some(SpecialEvent::Opened),
            Some("") => Some(SpecialEvent::Closed),
            _ => None,
        },
        // v2 open: `<id>,<name>,<monitor>` with any negative id; v2 close:
        // empty id field.
        "activespecialv2" => match (payload.split(',').next(), payload.split(',').nth(1)) {
            (Some(""), _) => Some(SpecialEvent::Closed),
            (Some(_), Some(SPECIAL_WORKSPACE_NAME)) => Some(SpecialEvent::Opened),
            _ => None,
        },
        _ => None,
    }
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
        IpcAvailability, SpecialEvent, active_window_query, active_workspace_query,
        classify_special_event, hide_command, is_special_workspace_open, judge_move_reply,
        monitors_query, parse_active_window_pid, parse_active_workspace_id, summon_move_command,
        toggle_special_command,
    };

    #[test]
    fn the_hide_command_is_a_silent_move_to_the_dedicated_special_workspace() {
        assert_eq!(
            hide_command(4242),
            r#"dispatch hl.dsp.window.move({ workspace = "special:rappel", follow = false, window = "pid:4242" })"#
        );
    }

    #[test]
    fn the_toggle_special_command_toggles_the_dedicated_workspace_in_one_dispatch() {
        // The live probe recorded exactly this dispatch: toggling the special
        // workspace hides the window while the user stands on the special
        // workspace and returns focus to the previous workspace.
        assert_eq!(
            toggle_special_command(),
            r#"dispatch hl.dsp.workspace.toggle_special("rappel")"#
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
    fn a_monitor_with_the_special_workspace_name_reports_it_open() {
        // The live probe shape while special:rappel is open and active.
        let reply =
            r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":-96,"name":"special:rappel"}}]"#;
        assert!(is_special_workspace_open(reply));
    }

    #[test]
    fn a_monitor_with_an_empty_special_workspace_reports_it_closed() {
        // The live probe shape while the special workspace is closed.
        let reply = r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":0,"name":""}}]"#;
        assert!(!is_special_workspace_open(reply));
    }

    #[test]
    fn a_monitor_without_a_special_workspace_field_reports_it_closed() {
        let reply = r#"[{"id":1,"name":"eDP-1","windows":3}]"#;
        assert!(!is_special_workspace_open(reply));
    }

    #[test]
    fn one_open_special_workspace_among_many_monitors_reports_it_open() {
        let reply = concat!(
            r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":0,"name":""}},"#,
            r#"{"id":2,"name":"HDMI-A-1","specialWorkspace":{"id":-96,"name":"special:rappel"}}]"#,
        );
        assert!(is_special_workspace_open(reply));
    }

    #[test]
    fn a_malformed_monitors_reply_reports_the_special_workspace_closed() {
        // Fail-safe: the caller falls back to the plain move, so a reply this
        // module cannot judge must never claim the special workspace is open.
        for reply in [
            "",
            "not json",
            "[]",
            r#"[{"id":1"#,
            r#"{"name":"special:rappel"}"#,
            r#"[{"specialWorkspace":"special:rappel"}]"#,
        ] {
            assert!(!is_special_workspace_open(reply), "{reply:?}");
        }
    }

    #[test]
    fn a_special_workspace_of_another_name_reports_it_closed() {
        let reply =
            r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":-96,"name":"special:other"}}]"#;
        assert!(!is_special_workspace_open(reply));
    }

    #[test]
    fn the_open_special_workspace_event_is_recognized_in_both_forms() {
        // The live probe recorded both forms together when the special
        // workspace became active; either one alone announces the opening.
        assert_eq!(
            classify_special_event("activespecial>>special:rappel,eDP-1"),
            Some(SpecialEvent::Opened)
        );
        assert_eq!(
            classify_special_event("activespecialv2>>-96,special:rappel,eDP-1"),
            Some(SpecialEvent::Opened)
        );
        // Event-socket lines arrive newline-terminated; the classification
        // must not depend on the terminator.
        assert_eq!(
            classify_special_event("activespecial>>special:rappel,eDP-1\n"),
            Some(SpecialEvent::Opened)
        );
    }

    #[test]
    fn the_closed_special_workspace_event_is_recognized_in_both_forms() {
        // The live probe recorded the close lines with empty id and name
        // fields; pin the verbatim shapes.
        assert_eq!(
            classify_special_event("activespecial>>,eDP-1"),
            Some(SpecialEvent::Closed)
        );
        assert_eq!(
            classify_special_event("activespecialv2>>,eDP-1"),
            Some(SpecialEvent::Closed)
        );
    }

    #[test]
    fn a_special_workspace_of_another_name_is_not_recognized() {
        for line in [
            "activespecial>>special:other,eDP-1",
            "activespecialv2>>-96,special:other,eDP-1",
        ] {
            assert_eq!(classify_special_event(line), None, "{line:?}");
        }
    }

    #[test]
    fn any_other_event_prefix_is_not_recognized() {
        // The `workspace`/`workspacev2` lines belong to the workspace-change
        // classification; no other event announces the special workspace.
        for line in [
            "workspace>>3",
            "workspacev2>>3,0",
            "openwindow>>7f0000,com.example.App,window title",
            "activewindow>>com.example.App,window title",
        ] {
            assert_eq!(classify_special_event(line), None, "{line:?}");
        }
    }

    #[test]
    fn an_empty_or_garbage_event_line_is_not_recognized() {
        for line in [
            "",
            "\n",
            "activespecial",
            "garbage",
            ">>special:rappel,eDP-1",
        ] {
            assert_eq!(classify_special_event(line), None, "{line:?}");
        }
    }

    #[test]
    fn the_monitors_query_asks_for_json_output() {
        assert_eq!(monitors_query(), "j/monitors");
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
