//! Pure Hyprland IPC message formatting and reply parsing.
//!
//! No socket types cross this boundary: the platform adapter sends the
//! formatted commands and hands the raw replies back, and this module only
//! formats and parses. The literal strings follow the Hyprland wire protocol:
//! one request per connection, and a window move travels as a
//! `dispatch hl.dsp.window.move({ ... })` command whose arguments are a Lua
//! table.

use std::path::PathBuf;

use rappel_core::ShellError;

/// The dedicated special workspace this app owns: hide moves the window into
/// it, the monitors reply reports its state through this exact name, and the
/// event-socket lines announce it under this exact name.
const SPECIAL_WORKSPACE_BARE_NAME: &str = "rappel";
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
/// workspace. The argument is the bare workspace name; the `special:` prefix
/// is implied by the toggle.
pub(crate) fn toggle_special_command() -> String {
    format!(r#"dispatch hl.dsp.workspace.toggle_special("{SPECIAL_WORKSPACE_BARE_NAME}")"#)
}

/// The query that reads every monitor as JSON; the `j/` prefix asks for the
/// JSON output form. The reply is a JSON array of monitor objects, each
/// carrying a `specialWorkspace` object that answers whether the dedicated
/// special workspace is open.
pub(crate) fn monitors_query() -> String {
    "j/monitors".to_owned()
}

/// The query that reads every client window as JSON; the `j/` prefix asks
/// for the JSON output form. The reply is a JSON array of client objects,
/// each carrying a `pid` and a `workspace` object whose `name` answers
/// which workspace the window sits on.
pub(crate) fn clients_query() -> String {
    "j/clients".to_owned()
}

/// Judges a `j/monitors` reply: whether the dedicated special workspace is
/// open. The reply is parsed with the JSON parser: the top level is an array
/// of monitor objects, and the workspace is open iff any monitor's
/// `specialWorkspace` field is an object whose `name` field is exactly
/// [`SPECIAL_WORKSPACE_NAME`]. The parser reads structure, not text: a string
/// value never passes for the `specialWorkspace` object, and a reply the
/// parser cannot read cannot be judged at all. A reply that cannot be judged
/// — malformed, empty, non-array, wrong-shaped, missing the field — reports
/// closed: the fail-safe that leaves the caller to fall back to the plain
/// move.
pub(crate) fn is_special_workspace_open(reply: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(reply).is_ok_and(|value| {
        value.as_array().is_some_and(|monitors| {
            monitors.iter().any(|monitor| {
                monitor
                    .get("specialWorkspace")
                    .and_then(serde_json::Value::as_object)
                    .and_then(|special| special.get("name"))
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|name| name == SPECIAL_WORKSPACE_NAME)
            })
        })
    })
}

/// Judges a `j/clients` reply: whether the client window carrying `pid` sits
/// on the dedicated special workspace. The reply is parsed with the JSON
/// parser: the top level is an array of client objects, the client whose
/// `pid` is a number equal to the wanted pid exactly is matched — never as a
/// prefix, never as a string — and the verdict is answered from that client
/// alone. The parser reads structure, not text: a window title carrying
/// braces, escaped quotes or key-lookalike text is a string value by
/// construction, never structure, and field order is irrelevant by
/// construction. The judge is the `name` inside the matched client's
/// `workspace` object, compared against [`SPECIAL_WORKSPACE_NAME`]: the name
/// is the robust judge — a negative workspace id also denotes special, but
/// the name is what the reply contract carries. `Some(true)` / `Some(false)`
/// is the verdict for the matched client; `None` — no client for the pid, or
/// a matched client whose workspace cannot be placed or carries no name — is
/// the unjudgeable answer the caller fails safe on: a hide that cannot place
/// its window dispatches nothing.
pub(crate) fn app_window_workspace_is_special(reply: &str, pid: u32) -> Option<bool> {
    let value = serde_json::from_str::<serde_json::Value>(reply).ok()?;
    let clients = value.as_array()?;
    let client = clients
        .iter()
        .filter_map(serde_json::Value::as_object)
        .find(|client| {
            client
                .get("pid")
                .and_then(serde_json::Value::as_u64)
                .and_then(|client_pid| u32::try_from(client_pid).ok())
                .is_some_and(|client_pid| client_pid == pid)
        })?;
    // The judge sits inside the matched client's workspace object: the
    // workspace must be an object, and the name key must be present — a
    // missing, null or non-object workspace, or a workspace carrying no name
    // key at all, reports None; a name that is not a string judges
    // not-special.
    let workspace = client
        .get("workspace")
        .and_then(serde_json::Value::as_object)?;
    let name = workspace.get("name")?;
    Some(
        name.as_str()
            .is_some_and(|name| name == SPECIAL_WORKSPACE_NAME),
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
/// Only the four event shapes qualify — the `activespecial` and its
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

/// Parses the `id` field out of a `j/activeworkspace` reply: the reply is
/// parsed with the JSON parser, and the `id` field must be a non-negative
/// integer for the verdict to succeed. The parser reads structure, not text:
/// a string value — a workspace named `id` — is never the field's value, and
/// a reply the parser cannot read cannot be judged at all. A reply without a
/// judgeable `id` is an error: summoning onto the wrong workspace is worse
/// than not summoning.
pub(crate) fn parse_active_workspace_id(reply: &str) -> Result<u32, ShellError> {
    let workspace_id = serde_json::from_str::<serde_json::Value>(reply)
        .ok()
        .and_then(|value| value.get("id").and_then(serde_json::Value::as_u64))
        .and_then(|id| u32::try_from(id).ok());
    match workspace_id {
        Some(workspace_id) => Ok(workspace_id),
        None => Err(ShellError::Ipc(format!(
            "the active workspace reply is malformed: {reply:?}"
        ))),
    }
}

/// Parses the `pid` field out of a `j/activewindow` reply, with the same
/// verdict as [`parse_active_workspace_id`]: the reply is parsed with the JSON
/// parser, and the `pid` field must be a non-negative integer for the verdict
/// to succeed. A reply the parser cannot read, or a `pid` field that is not a
/// non-negative integer, is an error: a confirmation that cannot judge fails
/// open rather than guessing.
pub(crate) fn parse_active_window_pid(reply: &str) -> Result<u32, ShellError> {
    let window_pid = serde_json::from_str::<serde_json::Value>(reply)
        .ok()
        .and_then(|value| value.get("pid").and_then(serde_json::Value::as_u64))
        .and_then(|pid| u32::try_from(pid).ok());
    match window_pid {
        Some(window_pid) => Ok(window_pid),
        None => Err(ShellError::Ipc(format!(
            "the active window reply is malformed: {reply:?}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rappel_core::ShellError;

    use super::{
        IpcAvailability, SPECIAL_WORKSPACE_BARE_NAME, SPECIAL_WORKSPACE_NAME, SpecialEvent,
        active_window_query, active_workspace_query, app_window_workspace_is_special,
        classify_special_event, clients_query, hide_command, is_special_workspace_open,
        judge_move_reply, monitors_query, parse_active_window_pid, parse_active_workspace_id,
        summon_move_command, toggle_special_command,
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
        // The wire contract: toggling the special workspace hides the window
        // while the user stands on the special workspace and returns focus to
        // the previous workspace.
        assert_eq!(
            toggle_special_command(),
            r#"dispatch hl.dsp.workspace.toggle_special("rappel")"#
        );
    }

    #[test]
    fn the_special_workspace_name_is_the_prefixed_toggle_name() {
        assert_eq!(
            SPECIAL_WORKSPACE_NAME,
            format!("special:{SPECIAL_WORKSPACE_BARE_NAME}")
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
        // The wire shape while special:rappel is open and active.
        let reply =
            r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":-96,"name":"special:rappel"}}]"#;
        assert!(is_special_workspace_open(reply));
    }

    #[test]
    fn a_monitor_with_an_empty_special_workspace_reports_it_closed() {
        // The wire shape while the special workspace is closed.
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
    fn a_duplicated_special_workspace_key_resolves_to_the_last_value() {
        // The decision: serde_json keeps the last of two duplicate keys, and
        // that resolution is the contract — the monitor's specialWorkspace
        // field is read as the parser resolves it. The scanner took the first
        // occurrence; that verdict is gone by design.
        let reply = concat!(
            r#"[{"id":1,"name":"eDP-1","#,
            r#""specialWorkspace":{"name":"special:other"},"#,
            r#""specialWorkspace":{"name":"special:rappel"}}]"#,
        );
        assert!(is_special_workspace_open(reply));
    }

    #[test]
    fn trailing_garbage_after_a_well_formed_monitors_reply_reports_closed() {
        // The decision: the parser's strictness is the contract. serde_json
        // rejects characters trailing the reply, so a well-formed reply with
        // junk after it is unjudgeable and fails safe to closed. The text
        // scanner this parser replaced read the first complete reply and
        // ignored what followed; that lenient verdict is gone by design.
        for reply in [
            concat!(
                r#"[{"id":1,"name":"eDP-1","#,
                r#""specialWorkspace":{"id":-96,"name":"special:rappel"}}] junk"#,
            ),
            concat!(
                r#"[{"id":1,"name":"eDP-1","#,
                r#""specialWorkspace":{"id":-96,"name":"special:rappel"}}] {"id":2}"#,
            ),
        ] {
            assert!(!is_special_workspace_open(reply), "{reply:?}");
        }
    }

    #[test]
    fn non_standard_json_replies_report_the_special_workspace_closed() {
        // The decision: strict RFC 8259 is the contract. Single-quoted
        // strings, unquoted keys, trailing commas and comments are all
        // outside it: the parser cannot read the reply, so the verdict fails
        // safe to closed. Any lenient reading is gone by design.
        for reply in [
            r#"[{'id':1,'specialWorkspace':{'name':'special:rappel'}}]"#,
            r#"[{id:1,"specialWorkspace":{"name":"special:rappel"}}]"#,
            r#"[{"id":1,"specialWorkspace":{"name":"special:rappel",}}]"#,
            r#"[{"id":1,"specialWorkspace":{"name":"special:rappel"}}] // note"#,
        ] {
            assert!(!is_special_workspace_open(reply), "{reply:?}");
        }
    }

    #[test]
    fn the_clients_query_asks_for_json_output() {
        assert_eq!(clients_query(), "j/clients");
    }

    /// A single-client `j/clients` reply in the field order the compositor
    /// emits: the workspace object before the `pid`, the trailing keys after
    /// it. The values are neutralised; the field order is the wire contract.
    fn clients_reply_in_the_emitted_field_order(pid: u32, workspace: &str) -> String {
        let mut reply = String::new();
        reply.push_str(concat!(
            r#"[{"address":"0x0","mapped":true,"hidden":false,"visible":true,"#,
            r#""acceptsInput":true,"at":[0,0],"size":[0,0],"workspace":"#,
        ));
        reply.push_str(workspace);
        reply.push_str(concat!(
            r#","floating":false,"monitor":0,"class":"App","title":"App","#,
            r#""initialClass":"App","initialTitle":"App","pid":"#,
        ));
        reply.push_str(&pid.to_string());
        reply.push_str(concat!(
            r#","xwayland":false,"pinned":false,"pinFullscreened":false,"#,
            r#""fullscreen":0,"fullscreenClient":0,"fullscreenHandler":"default","#,
            r#""allowedOverFullscreen":true,"grouped":[],"tags":[],"#,
            r#""swallowing":"0x0","focusHistoryID":0,"inhibitingIdle":false,"#,
            r#""xdgTag":"","xdgDescription":"","contentType":"none","#,
            r#""tearingHint":false,"stableId":"0x0"}]"#,
        ));
        reply
    }

    #[test]
    fn the_app_window_workspace_is_special_when_the_reply_carries_the_emitted_field_order() {
        // The emitted shape places the workspace object before the `pid` and
        // the trailing keys after it: the verdict cannot depend on field
        // order, in either direction.
        let reply =
            clients_reply_in_the_emitted_field_order(4242, r#"{"id":-96,"name":"special:rappel"}"#);
        assert_eq!(app_window_workspace_is_special(&reply, 4242), Some(true));
    }

    #[test]
    fn the_app_window_workspace_is_not_special_when_the_reply_carries_the_emitted_field_order() {
        let reply = clients_reply_in_the_emitted_field_order(4242, r#"{"id":1,"name":"1"}"#);
        assert_eq!(app_window_workspace_is_special(&reply, 4242), Some(false));
    }

    #[test]
    fn the_app_window_workspace_is_special_when_the_client_sits_on_the_dedicated_workspace() {
        let reply = r#"[{"id":5,"pid":4242,"workspace":{"id":-96,"name":"special:rappel"}}]"#;
        assert_eq!(app_window_workspace_is_special(reply, 4242), Some(true));
    }

    #[test]
    fn the_app_window_workspace_is_not_special_when_the_client_sits_on_a_normal_workspace() {
        let reply = r#"[{"id":5,"pid":4242,"workspace":{"id":2,"name":"2"}}]"#;
        assert_eq!(app_window_workspace_is_special(reply, 4242), Some(false));
    }

    #[test]
    fn the_app_window_client_is_found_among_many_clients_in_either_order() {
        let other_first = concat!(
            r#"[{"id":5,"pid":111,"workspace":{"id":2,"name":"2"}},"#,
            r#"{"id":6,"pid":4242,"workspace":{"id":-96,"name":"special:rappel"}}]"#,
        );
        assert_eq!(
            app_window_workspace_is_special(other_first, 4242),
            Some(true)
        );
        let app_first = concat!(
            r#"[{"id":6,"pid":4242,"workspace":{"id":-96,"name":"special:rappel"}},"#,
            r#"{"id":5,"pid":111,"workspace":{"id":2,"name":"2"}}]"#,
        );
        assert_eq!(app_window_workspace_is_special(app_first, 4242), Some(true));
    }

    #[test]
    fn the_app_window_client_is_found_among_many_clients_emitted_in_the_compositor_field_order() {
        // Every client carries the emitted field order — the workspace object
        // before the `pid`, a trailing key after it. The app's client sits
        // first and last in turn; the verdict cannot depend on the order of
        // the clients, nor on the field order within one.
        let app_first = concat!(
            r#"[{"workspace":{"id":-96,"name":"special:rappel"},"pid":4242,"stableId":"0x1"},{"#,
            r#""workspace":{"id":2,"name":"2"},"pid":111,"stableId":"0x2"}]"#,
        );
        assert_eq!(app_window_workspace_is_special(app_first, 4242), Some(true));
        let app_last = concat!(
            r#"[{"workspace":{"id":2,"name":"2"},"pid":111,"stableId":"0x1"},{"#,
            r#""workspace":{"id":-96,"name":"special:rappel"},"pid":4242,"stableId":"0x2"}]"#,
        );
        assert_eq!(app_window_workspace_is_special(app_last, 4242), Some(true));
    }

    #[test]
    fn a_window_title_carrying_braces_or_escaped_quotes_changes_no_verdict() {
        // The parser reads structure, not text: a title carrying braces, or
        // quote-like characters escaped by the wire, is a string value by
        // construction, never structure — and the embedded key-lookalike text
        // is a string value, never a key.
        let reply = concat!(
            r#"[{"workspace":{"id":-96,"name":"special:rappel"},"title":"a { \"pid\": 1 } \"workspace\" b","#,
            r#""pid":4242,"stableId":"0x1"}]"#,
        );
        assert_eq!(app_window_workspace_is_special(reply, 4242), Some(true));
    }

    #[test]
    fn a_name_key_outside_the_workspace_object_is_not_the_judge() {
        // The judge is the name inside the client's workspace object: a
        // workspace carrying no name cannot be judged, and a `"name"` key
        // elsewhere in the client object — however close it sits to the
        // workspace — is not the workspace's name.
        let emitted =
            r#"[{"workspace":{"id":-96},"name":"special:rappel","pid":4242,"stableId":"0x1"}]"#;
        assert_eq!(app_window_workspace_is_special(emitted, 4242), None);
        let pid_first = r#"[{"pid":4242,"workspace":{"id":-96},"name":"special:rappel"}]"#;
        assert_eq!(app_window_workspace_is_special(pid_first, 4242), None);
    }

    #[test]
    fn the_pid_must_match_exactly_and_never_as_a_prefix() {
        // 42420 is not 4242: the digits must parse to the pid exactly.
        let reply = r#"[{"id":5,"pid":42420,"workspace":{"id":-96,"name":"special:rappel"}}]"#;
        assert_eq!(app_window_workspace_is_special(reply, 4242), None);
    }

    #[test]
    fn the_workspace_name_is_the_judge_and_never_the_workspace_id() {
        // A negative id also denotes special, but the name is the robust
        // judge: a client under a negative id of another name is not on
        // this app's special workspace, and a client under the special
        // name is — whatever the id carries.
        let other_name = r#"[{"id":5,"pid":4242,"workspace":{"id":-96,"name":"special:other"}}]"#;
        assert_eq!(
            app_window_workspace_is_special(other_name, 4242),
            Some(false)
        );
        let special_name = r#"[{"id":5,"pid":4242,"workspace":{"id":0,"name":"special:rappel"}}]"#;
        assert_eq!(
            app_window_workspace_is_special(special_name, 4242),
            Some(true)
        );
    }

    #[test]
    fn a_clients_reply_without_a_client_for_the_pid_reports_none() {
        for reply in [
            "",
            "not json",
            "[]",
            r#"[{"id":5,"pid":999,"workspace":{"id":-96,"name":"special:rappel"}}]"#,
            r#"[{"id":5,"pid":"4242","workspace":{"id":-96,"name":"special:rappel"}}]"#,
            r#"[{"id":5,"workspace":{"id":-96,"name":"special:rappel"}}]"#,
        ] {
            assert_eq!(
                app_window_workspace_is_special(reply, 4242),
                None,
                "{reply:?}"
            );
        }
    }

    #[test]
    fn a_matched_client_without_a_judgeable_workspace_reports_none() {
        for reply in [
            r#"[{"id":5,"pid":4242}]"#,
            r#"[{"id":5,"pid":4242,"workspace":null}]"#,
            r#"[{"id":5,"pid":4242,"workspace":{"id":-96}]"#,
            r#"[{"id":5,"pid":4242,"workspace":{"id":-96"#,
        ] {
            assert_eq!(
                app_window_workspace_is_special(reply, 4242),
                None,
                "{reply:?}"
            );
        }
    }

    #[test]
    fn a_clients_window_value_that_looks_like_the_pid_key_is_not_mistaken_for_it() {
        // The parser reads the client's `pid` field by structure: a `"pid"`
        // string value — a window titled `pid` — is never read for the key,
        // and the match lands on the client's real pid field.
        let reply =
            r#"[{"title":"pid","pid":4242,"workspace":{"id":-96,"name":"special:rappel"}}]"#;
        assert_eq!(app_window_workspace_is_special(reply, 4242), Some(true));
    }

    #[test]
    fn trailing_garbage_after_a_well_formed_clients_reply_reports_none() {
        // The decision: the parser's strictness is the contract — trailing
        // characters make the whole reply unjudgeable, and the clients judge
        // answers None. The old scanner's habit of reading the first complete
        // array is gone by design.
        let reply = r#"[{"id":5,"pid":4242,"workspace":{"id":-96,"name":"special:rappel"}}] junk"#;
        assert_eq!(app_window_workspace_is_special(reply, 4242), None);
    }

    #[test]
    fn non_standard_json_clients_replies_report_none() {
        // The decision: strict RFC 8259 is the contract — single-quoted
        // strings, unquoted keys, trailing commas and comments are all
        // unjudgeable, and the clients judge answers None for each. The
        // parser's strictness is the contract; the scanner's lenient verdict
        // is gone by design.
        for reply in [
            r#"[{'pid':4242,'workspace':{'name':'special:rappel'}}]"#,
            r#"[{pid:4242,"workspace":{"name":"special:rappel"}}]"#,
            r#"[{"pid":4242,"workspace":{"name":"special:rappel",}}]"#,
            r#"[{"pid":4242,"workspace":{"name":"special:rappel"}}] // note"#,
        ] {
            assert_eq!(
                app_window_workspace_is_special(reply, 4242),
                None,
                "{reply:?}"
            );
        }
    }

    #[test]
    fn a_duplicated_pid_key_resolves_to_the_last_value_in_either_order() {
        // The decision: serde_json keeps the last of two duplicate keys, and
        // that resolution is the contract — the judge reads the client's pid
        // field as the parser resolves it, never as the scanner would have.
        // The scanner took the first occurrence; that verdict is gone by
        // design. Pinned in both orders: the last pid 4242 matches the app;
        // the last pid 999 does not, and the verdict is None.
        let app_last = r#"[{"pid":999,"pid":4242,"workspace":{"id":-96,"name":"special:rappel"}}]"#;
        assert_eq!(app_window_workspace_is_special(app_last, 4242), Some(true));
        let other_last =
            r#"[{"pid":4242,"pid":999,"workspace":{"id":-96,"name":"special:rappel"}}]"#;
        assert_eq!(app_window_workspace_is_special(other_last, 4242), None);
    }

    #[test]
    fn an_escaped_special_workspace_name_is_decoded_and_judged_open() {
        // The one known case where the parser is MORE lenient than the old
        // scanner, and a decision, not an accident: the wire contract carries
        // the name, and the parser decodes escapes by design — the decoded
        // string is the name the judge compares. The scanner compared raw
        // text and read the escape as mismatch; that verdict is gone.
        let monitors = r#"[{"specialWorkspace":{"name":"special:rapp\u0065l"}}]"#;
        assert!(is_special_workspace_open(monitors));
        let clients = r#"[{"pid":4242,"workspace":{"name":"special:\u0072appel"}}]"#;
        assert_eq!(app_window_workspace_is_special(clients, 4242), Some(true));
    }

    #[test]
    fn a_top_level_object_instead_of_an_array_is_unjudgeable_in_the_fail_safe_direction() {
        // The decision: the reply contract is an array of monitors/clients;
        // a bare object is the wrong shape, and the fail-safe direction is
        // taken — closed for monitors, None for clients. The verdict shift is
        // recorded, not absorbed: the old scanner walked top-level objects
        // without the array requirement and could judge a bare object open /
        // special, while the parser reports unjudgeable — the scanner's
        // lenient verdict is gone by design.
        let reply = r#"{"specialWorkspace":{"name":"special:rappel"}}"#;
        assert!(!is_special_workspace_open(reply));
        assert_eq!(app_window_workspace_is_special(reply, 4242), None);
    }

    #[test]
    fn a_pid_or_workspace_key_nested_in_a_sub_object_is_not_the_clients_field() {
        // The decision: the parser reads the client's direct fields only —
        // a `pid` or `workspace` key buried inside a sub-object of the client
        // is not its field, so the verdict flips toward None (the scanner's
        // text search would have found the buried key; that is gone by
        // design).
        let buried_pid = concat!(
            r#"[{"id":5,"meta":{"pid":4242},"#,
            r#""workspace":{"id":-96,"name":"special:rappel"}}]"#,
        );
        assert_eq!(app_window_workspace_is_special(buried_pid, 4242), None);
        let buried_workspace =
            r#"[{"id":5,"pid":4242,"meta":{"workspace":{"name":"special:rappel"}}}]"#;
        assert_eq!(
            app_window_workspace_is_special(buried_workspace, 4242),
            None
        );
    }

    #[test]
    fn the_open_special_workspace_event_is_recognized_in_both_forms() {
        // The event contract broadcasts both open forms together when the
        // special workspace becomes active; either one alone announces the
        // opening.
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
        // The event contract carries the close lines with empty id and name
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
    fn trailing_garbage_after_a_well_formed_active_window_reply_is_an_error() {
        // The decision: the parser's strictness is the contract — trailing
        // characters make the reply unjudgeable, and the loud verdict is the
        // error. The old scanner read the first complete object and ignored
        // the junk; that lenient verdict is gone by design.
        for reply in [r#"{"pid":4242} junk"#, r#"{"pid":4242} {"pid":7}"#] {
            assert!(parse_active_window_pid(reply).is_err(), "{reply:?}");
        }
    }

    #[test]
    fn non_standard_json_active_window_replies_are_an_error() {
        // The decision: strict RFC 8259 is the contract — single-quoted
        // strings, unquoted keys, trailing commas, comments, fractional
        // numbers and leading-zero numbers are all non-RFC forms the parser
        // refuses, and the loud verdict is the error. A fractional pid parses
        // as a number but is not an integer, so the integer read refuses it
        // just the same. The parser's strictness is the contract; the
        // scanner's lenient verdict is gone by design.
        for reply in [
            r#"{'pid':4242}"#,
            r#"{pid:4242}"#,
            r#"{"pid":4242,}"#,
            r#"{"pid":4242} // note"#,
            r#"{"pid":4242.0}"#,
            r#"{"pid":007}"#,
        ] {
            assert!(parse_active_window_pid(reply).is_err(), "{reply:?}");
        }
    }

    #[test]
    fn a_duplicated_pid_key_in_an_active_window_reply_resolves_to_the_last_value() {
        // The decision: serde_json keeps the last of two duplicate keys, and
        // that resolution is the contract — the judge reads the pid field as
        // the parser resolves it. The scanner took the first occurrence; that
        // verdict is gone by design. Pinned in both orders.
        assert_eq!(
            parse_active_window_pid(r#"{"pid":999,"pid":4242}"#),
            Ok(4242)
        );
        assert_eq!(
            parse_active_window_pid(r#"{"pid":4242,"pid":999}"#),
            Ok(999)
        );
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
    fn trailing_garbage_after_a_well_formed_workspace_reply_is_an_error() {
        // The decision: the parser's strictness is the contract — trailing
        // characters make the reply unjudgeable, and the loud verdict is the
        // error. The old scanner read the first complete object and ignored
        // the junk; that lenient verdict is gone by design.
        for reply in [r#"{"id":5} junk"#, r#"{"id":5} {"id":6}"#] {
            assert!(parse_active_workspace_id(reply).is_err(), "{reply:?}");
        }
    }

    #[test]
    fn non_standard_json_workspace_replies_are_an_error() {
        // The decision: strict RFC 8259 is the contract — single-quoted
        // strings, unquoted keys, trailing commas and comments are all
        // unjudgeable, and the loud verdict is the error. The parser's
        // strictness is the contract; the scanner's lenient verdict is gone
        // by design.
        for reply in [
            r#"{'id':5}"#,
            r#"{id:5}"#,
            r#"{"id":5,}"#,
            r#"{"id":5} // note"#,
        ] {
            assert!(parse_active_workspace_id(reply).is_err(), "{reply:?}");
        }
    }

    #[test]
    fn a_fractional_workspace_id_is_an_error_because_the_field_must_be_an_integer() {
        // The decision: the judge field must be a non-negative integer. A
        // fractional number parses as JSON but is not an integer, so the
        // integer read refuses it and the loud verdict is the error — the
        // parser's strictness is the contract, and the scanner's verdict of
        // truncating the fraction to an integer is gone by design.
        assert!(parse_active_workspace_id(r#"{"id":5.5}"#).is_err());
    }

    #[test]
    fn a_duplicated_id_key_in_a_workspace_reply_resolves_to_the_last_value() {
        // The decision: serde_json keeps the last of two duplicate keys, and
        // that resolution is the contract — the judge reads the id field as
        // the parser resolves it. The scanner took the first occurrence; that
        // verdict is gone by design. Pinned in both orders.
        assert_eq!(parse_active_workspace_id(r#"{"id":5,"id":9}"#), Ok(9));
        assert_eq!(parse_active_workspace_id(r#"{"id":9,"id":5}"#), Ok(5));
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
