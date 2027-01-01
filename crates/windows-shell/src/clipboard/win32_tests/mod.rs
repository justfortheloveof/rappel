//! End-to-end tests against the real Windows clipboard.
//!
//! These tests require an interactive Windows desktop with a working clipboard
//! and monitor. They run serially through a process-wide lock held by each test
//! harness and replace the current clipboard content without saving or
//! restoring it. Waits are bounded, and cleanup runs on both success and
//! unwind.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use rappel_core::{CapturedContent, FormatRole, Representation, RestoreOutcome};

use fixture::{FormatSnapshot, Snapshot};
use harness::ShellHarness;

mod capture_restore;
mod contention;
mod echo;
mod fidelity;
mod fixture;
mod harness;
mod limits;
mod monitoring;

const CF_TEXT: u32 = 1;
const CF_BITMAP: u32 = 2;
const CF_METAFILEPICT: u32 = 3;
const CF_OEMTEXT: u32 = 7;
const CF_DIB: u32 = 8;
const CF_PALETTE: u32 = 9;
const CF_UNICODETEXT: u32 = 13;
const CF_ENHMETAFILE: u32 = 14;
const CF_HDROP: u32 = 15;
const CF_LOCALE: u32 = 16;
const CF_DIBV5: u32 = 17;
const CF_OWNERDISPLAY: u32 = 0x0080;
const CF_DSPTEXT: u32 = 0x0081;
const CF_DSPBITMAP: u32 = 0x0082;
const CF_DSPMETAFILEPICT: u32 = 0x0083;
const CF_DSPENHMETAFILE: u32 = 0x008E;
const CF_GDIOBJFIRST: u32 = 0x0300;
const CF_GDIOBJLAST: u32 = 0x03FF;

/// Bound for waits on a start, capture or restore event.
pub(super) const EVENT_DEADLINE: Duration = Duration::from_secs(5);
/// Bound for checking the default shutdown limit.
pub(super) const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(3);
/// Quiet window for asserting that no extra event arrives.
pub(super) const QUIET_PERIOD: Duration = Duration::from_millis(250);

static SUITE_LOCK: Mutex<()> = Mutex::new(());

/// Holds the process-wide clipboard lock until it drops.
struct SuiteGuard {
    _guard: MutexGuard<'static, ()>,
}

/// Takes the process-wide clipboard lock for the rest of the test.
fn lock_suite() -> SuiteGuard {
    SuiteGuard {
        _guard: SUITE_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    }
}

/// Shared failure context for a bounded wait timeout.
struct TimeoutReport<'a> {
    row: &'a str,
    condition: &'a str,
    elapsed: Duration,
    deadline: Duration,
    clipboard: &'a str,
    pending_captures: usize,
    pending_outcomes: usize,
    wakes: u64,
}

impl TimeoutReport<'_> {
    fn message(&self) -> String {
        format!(
            "{}: timed out after {:.3}s waiting for {} (deadline {:.3}s); clipboard: {}; pending captures: {}, pending outcomes: {}, wakes: {}",
            self.row,
            self.elapsed.as_secs_f64(),
            self.condition,
            self.deadline.as_secs_f64(),
            self.clipboard,
            self.pending_captures,
            self.pending_outcomes,
            self.wakes,
        )
    }
}

/// Describes a payload by presence and length only.
fn describe_bytes(bytes: Option<&[u8]>) -> String {
    match bytes {
        Some(bytes) => format!("{} bytes", bytes.len()),
        None => "no bytes".to_owned(),
    }
}

/// Asserts two optional payloads match without printing their contents.
fn assert_bytes_match(
    context: &str,
    expected: Option<&[u8]>,
    actual: Option<&[u8]>,
    snapshot_summary: &str,
) {
    if expected == actual {
        return;
    }
    panic!(
        "{context}: payload bytes differ (expected {}, got {}): {snapshot_summary}",
        describe_bytes(expected),
        describe_bytes(actual)
    );
}

fn expected_label(format: &FormatSnapshot) -> String {
    if let Some(name) = &format.name {
        return name.clone();
    }
    match format.id {
        CF_TEXT => "CF_TEXT".to_owned(),
        CF_BITMAP => "CF_BITMAP".to_owned(),
        CF_METAFILEPICT => "CF_METAFILEPICT".to_owned(),
        CF_OEMTEXT => "CF_OEMTEXT".to_owned(),
        CF_DIB => "CF_DIB".to_owned(),
        CF_PALETTE => "CF_PALETTE".to_owned(),
        CF_UNICODETEXT => "CF_UNICODETEXT".to_owned(),
        CF_ENHMETAFILE => "CF_ENHMETAFILE".to_owned(),
        CF_HDROP => "CF_HDROP".to_owned(),
        CF_LOCALE => "CF_LOCALE".to_owned(),
        CF_DIBV5 => "CF_DIBV5".to_owned(),
        CF_OWNERDISPLAY => "CF_OWNERDISPLAY".to_owned(),
        CF_DSPTEXT => "CF_DSPTEXT".to_owned(),
        CF_DSPBITMAP => "CF_DSPBITMAP".to_owned(),
        CF_DSPMETAFILEPICT => "CF_DSPMETAFILEPICT".to_owned(),
        CF_DSPENHMETAFILE => "CF_DSPENHMETAFILE".to_owned(),
        id => format!("Format 0x{id:04X}"),
    }
}

fn expected_role(format: &FormatSnapshot) -> FormatRole {
    if is_denied_format(format.id) {
        return FormatRole::Denied;
    }
    if format.name.as_deref().is_some_and(is_marker_name) {
        return FormatRole::Marker;
    }
    if format.id == CF_LOCALE {
        return FormatRole::Context;
    }
    FormatRole::Content
}

fn is_denied_format(id: u32) -> bool {
    matches!(
        id,
        CF_BITMAP
            | CF_METAFILEPICT
            | CF_PALETTE
            | CF_ENHMETAFILE
            | CF_OWNERDISPLAY
            | CF_DSPTEXT
            | CF_DSPBITMAP
            | CF_DSPMETAFILEPICT
            | CF_DSPENHMETAFILE
    ) || (CF_GDIOBJFIRST..=CF_GDIOBJLAST).contains(&id)
}

fn is_marker_name(name: &str) -> bool {
    const MARKERS: [&str; 3] = [
        "ExcludeClipboardContentFromMonitorProcessing",
        "Clipboard Viewer Ignore",
        "CanIncludeInClipboardHistory",
    ];
    MARKERS
        .iter()
        .any(|marker| name.eq_ignore_ascii_case(marker))
}

fn expected_size(format: &FormatSnapshot, role: FormatRole) -> Option<u64> {
    if role == FormatRole::Denied {
        None
    } else {
        format.size
    }
}

fn expected_bytes(format: &FormatSnapshot, role: FormatRole) -> Option<&[u8]> {
    if role == FormatRole::Denied {
        return None;
    }
    format.bytes.as_deref().filter(|bytes| !bytes.is_empty())
}

/// Finds one format in a snapshot or reports its absence with the summary.
fn snapshot_format<'a>(case: &str, snapshot: &'a Snapshot, format_id: u32) -> &'a FormatSnapshot {
    snapshot
        .formats
        .iter()
        .find(|format| format.id == format_id)
        .unwrap_or_else(|| {
            panic!(
                "{case}: snapshot does not contain format {format_id}: {}",
                snapshot.summary()
            )
        })
}

/// Asserts a snapshot format's bytes match without printing their contents.
fn assert_snapshot_block_bytes<'a>(
    case: &str,
    snapshot: &'a Snapshot,
    format_id: u32,
    expected: &[u8],
) -> &'a FormatSnapshot {
    let format = snapshot_format(case, snapshot, format_id);
    assert_bytes_match(
        &format!("{case}: snapshot format {format_id}"),
        Some(expected),
        format.bytes.as_deref(),
        &snapshot.summary(),
    );
    format
}

/// Asserts a snapshot format is a denied handle recorded by identity only.
fn assert_denied_snapshot_format(case: &str, snapshot: &Snapshot, format_id: u32, context: &str) {
    let summary = snapshot.summary();
    let format = snapshot_format(case, snapshot, format_id);
    assert!(
        format.denied,
        "{case}: {context} format {format_id} is not denied: {summary}"
    );
    assert!(
        format.size.is_none() && format.lock_count.is_none() && format.bytes.is_none(),
        "{case}: {context} format {format_id} has metadata or bytes: {summary}"
    );
}

/// Asserts a captured representation is a bare denied handle.
fn assert_denied_representation(case: &str, representation: &Representation, summary: &str) {
    assert_eq!(
        representation.role(),
        FormatRole::Denied,
        "{case}: format {} role differs: {summary}",
        representation.format_id()
    );
    assert_eq!(
        representation.size(),
        None,
        "{case}: format {} size differs: {summary}",
        representation.format_id()
    );
    assert!(
        representation.bytes().is_none(),
        "{case}: format {} has bytes: {summary}",
        representation.format_id()
    );
    assert!(
        !representation.is_retained(),
        "{case}: format {} was retained: {summary}",
        representation.format_id()
    );
}

/// Asserts the captured Bundle matches the fixture snapshot entry for entry.
fn assert_bundle_matches_snapshot(case: &str, captured: &CapturedContent, snapshot: &Snapshot) {
    let summary = snapshot.summary();
    assert!(
        snapshot.formats.len() <= 256,
        "{case}: snapshot has more than 256 formats: {summary}"
    );
    assert_eq!(
        captured.bundle().len(),
        snapshot.formats.len(),
        "{case}: bundle length differs from snapshot: {summary}"
    );

    for (index, (representation, format)) in
        captured.bundle().iter().zip(&snapshot.formats).enumerate()
    {
        let context = format!(
            "{case}: representation {index} format {} disagrees with snapshot",
            representation.format_id()
        );
        let role = expected_role(format);
        let size = expected_size(format, role);

        assert_eq!(
            representation.format_id(),
            format.id,
            "{context}: format id differs (expected {}, got {}): {summary}",
            format.id,
            representation.format_id()
        );
        assert_eq!(
            representation.label(),
            expected_label(format),
            "{context}: label differs: {summary}"
        );
        assert_eq!(
            representation.size(),
            size,
            "{context}: size differs (expected {size:?}, got {:?}): {summary}",
            representation.size()
        );
        assert_bytes_match(
            &format!("{context}: bytes"),
            expected_bytes(format, role),
            representation.bytes().map(|bytes| bytes.as_ref()),
            &summary,
        );
        assert_eq!(
            representation.role(),
            role,
            "{context}: role differs: {summary}"
        );
        assert!(
            !representation.is_process_local_reference(),
            "{context}: format is marked process-local: {summary}"
        );
        if role != FormatRole::Denied {
            assert!(
                format.size.is_some(),
                "{case}: snapshot format {} has no size: {summary}",
                format.id
            );
            if format.bytes.as_ref().is_some_and(|bytes| !bytes.is_empty()) {
                assert!(
                    representation.is_retained(),
                    "{case}: small non-empty format {} was not retained: {summary}",
                    format.id
                );
            }
        }
    }
}

/// Finds one representation in a captured Bundle or reports its absence.
fn bundle_representation<'a>(
    case: &str,
    captured: &'a CapturedContent,
    format_id: u32,
    summary: &str,
) -> &'a Representation {
    captured
        .bundle()
        .iter()
        .find(|representation| representation.format_id() == format_id)
        .unwrap_or_else(|| panic!("{case}: bundle is missing format {format_id}: {summary}"))
}

/// One format's expected block bytes and snapshot for a single-block check.
struct BlockCheck<'a> {
    case: &'a str,
    format_id: u32,
    label: &'a str,
    bytes: &'a [u8],
    snapshot: &'a Snapshot,
}

/// Asserts one content representation matches its expected block.
fn assert_representation_block(captured: &CapturedContent, check: &BlockCheck<'_>) {
    let format_id = check.format_id;
    let snapshot = check.snapshot;
    let summary = snapshot.summary();
    let representation = bundle_representation(check.case, captured, format_id, &summary);
    assert_eq!(
        representation.label(),
        check.label,
        "{}: label differs for format {format_id}: {summary}",
        check.case
    );
    assert_eq!(
        representation.role(),
        FormatRole::Content,
        "{}: role differs for format {format_id}: {summary}",
        check.case
    );
    assert_eq!(
        representation.size(),
        Some(check.bytes.len() as u64),
        "{}: size differs for format {format_id}: {summary}",
        check.case
    );
    assert!(
        representation.is_retained(),
        "{}: format {format_id} was not retained: {summary}",
        check.case
    );
    let bytes = representation
        .bytes()
        .unwrap_or_else(|| panic!("{}: format {format_id} has no bytes: {summary}", check.case));
    assert_bytes_match(
        &format!("{}: retained format {format_id}", check.case),
        Some(check.bytes),
        Some(bytes.as_ref()),
        &summary,
    );
}

/// Writes a capture back through the shell and asserts acceptance.
fn write_and_await_accepted(
    case: &str,
    harness: &mut ShellHarness,
    captured: CapturedContent,
    snapshot: &Snapshot,
) {
    let summary = snapshot.summary();
    let write_result = harness.write(captured);
    assert!(
        write_result.is_ok(),
        "{case}: write failed: {write_result:?}; {summary}"
    );
    let outcome = harness.await_restore_outcome(case);
    assert_eq!(
        outcome,
        RestoreOutcome::Accepted,
        "{case}: restore outcome differs: {summary}"
    );
}

/// Asserts one expected block restores verbatim through the fixture.
fn assert_restores_block(
    harness: &mut ShellHarness,
    captured: CapturedContent,
    check: &BlockCheck<'_>,
) {
    let format_id = check.format_id;
    let snapshot = check.snapshot;
    let summary = snapshot.summary();
    write_and_await_accepted(check.case, harness, captured, snapshot);
    let restored = match harness.fixture().read_block(format_id) {
        Ok(Some(restored)) => restored,
        Ok(None) => {
            let after = harness.fixture().snapshot(check.case);
            panic!(
                "{}: restored format {format_id} is missing; capture snapshot: {summary}; post-restore clipboard: {}",
                check.case,
                after.summary()
            );
        }
        Err(error) => {
            let after = harness.fixture().snapshot(check.case);
            panic!(
                "{}: restored format {format_id} could not be read: {error}; capture snapshot: {summary}; post-restore clipboard: {}",
                check.case,
                after.summary()
            );
        }
    };
    if restored != check.bytes {
        let after = harness.fixture().snapshot(check.case);
        panic!(
            "{}: restored format {format_id} bytes differ (expected {} bytes, got {} bytes); capture snapshot: {summary}; post-restore clipboard: {}",
            check.case,
            check.bytes.len(),
            restored.len(),
            after.summary()
        );
    }
}

/// Copies each retained representation's bytes by format id for restore checks.
fn retained_blocks(captured: &CapturedContent) -> Vec<(u32, Vec<u8>)> {
    captured
        .bundle()
        .iter()
        .filter_map(|representation| {
            let bytes = representation.bytes()?;
            Some((representation.format_id(), bytes.to_vec()))
        })
        .collect()
}

/// Asserts every retained block reads back verbatim after a restore.
fn assert_retained_restored(case: &str, harness: &ShellHarness, retained: &[(u32, Vec<u8>)]) {
    let snapshot = harness.fixture().snapshot(case);
    assert_retained_restored_in(case, &snapshot, retained);
}

/// Asserts every retained block reads back verbatim in a restored snapshot.
fn assert_retained_restored_in(case: &str, snapshot: &Snapshot, retained: &[(u32, Vec<u8>)]) {
    let summary = snapshot.summary();
    for (format_id, expected) in retained {
        let actual = snapshot
            .formats
            .iter()
            .find(|format| format.id == *format_id)
            .and_then(|format| format.bytes.as_deref());
        if actual == Some(expected.as_slice()) {
            continue;
        }
        let actual_description = match actual {
            Some(bytes) if bytes.len() == expected.len() => {
                format!("{} bytes (content differs)", bytes.len())
            }
            bytes => describe_bytes(bytes),
        };
        panic!(
            "{case}: restored format {format_id} bytes differ (expected {} bytes, got {actual_description}): {summary}",
            expected.len()
        );
    }
}

/// Asserts retained formats appear in the restored snapshot in recorded order.
fn assert_retained_restore_order(case: &str, snapshot: &Snapshot, retained: &[(u32, Vec<u8>)]) {
    let expected: Vec<u32> = retained.iter().map(|(format_id, _)| *format_id).collect();
    let actual: Vec<u32> = snapshot
        .formats
        .iter()
        .map(|format| format.id)
        .filter(|format_id| expected.contains(format_id))
        .collect();
    assert_eq!(
        actual,
        expected,
        "{case}: restored retained formats are out of order: {}",
        snapshot.summary()
    );
}
