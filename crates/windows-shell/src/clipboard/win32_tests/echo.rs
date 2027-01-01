//! Own-write echo suppression and genuine new-copy behavior.

use rappel_core::{CapturedContent, Kind, SizeBudget};

use super::fixture::{self, Snapshot};
use super::harness::ShellHarness;
use super::{
    CF_LOCALE, assert_bundle_matches_snapshot, assert_retained_restore_order,
    assert_retained_restored_in, assert_snapshot_block_bytes, lock_suite, retained_blocks,
    write_and_await_accepted,
};

struct OwnWrite {
    harness: ShellHarness,
    retained: Vec<(u32, Vec<u8>)>,
}

fn assert_text_capture(
    case: &str,
    captured: &CapturedContent,
    expected_text: &str,
    snapshot: &Snapshot,
) {
    let summary = snapshot.summary();
    assert_eq!(
        captured.kind(),
        Kind::Text,
        "{case}: capture kind differs: {summary}"
    );
    let display_text = captured.display_text();
    assert!(
        display_text == expected_text,
        "{case}: display text differs (expected {} bytes, got {} bytes): {summary}",
        expected_text.len(),
        display_text.len(),
    );
}

fn own_write_without_echo(case: &str, text: &str, blocks: &[(u32, Vec<u8>)]) -> OwnWrite {
    let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
    harness.set_blocks(case, blocks);
    let captured = harness.await_capture(case);
    let snapshot = harness.fixture().snapshot(case);
    for (format_id, bytes) in blocks {
        assert_snapshot_block_bytes(case, &snapshot, *format_id, bytes);
    }
    assert_bundle_matches_snapshot(case, &captured, &snapshot);
    assert_text_capture(case, &captured, text, &snapshot);
    harness.await_wakes(case, 1);

    let retained = retained_blocks(&captured);
    write_and_await_accepted(case, &mut harness, captured, &snapshot);
    harness.await_wakes(case, 2);
    harness.assert_quiet(case, 2);
    OwnWrite { harness, retained }
}

#[test]
fn own_write_yields_one_accepted_outcome_and_no_echo_capture() {
    const CASE: &str = "own write yields one accepted outcome and no echo capture";
    const TEXT: &str = "Rappel own write echo suppression";

    let blocks = fixture::stable_text_blocks(TEXT);
    let OwnWrite { harness, retained } = own_write_without_echo(CASE, TEXT, &blocks);
    let restored = harness.fixture().snapshot(CASE);
    let summary = restored.summary();
    assert!(
        retained
            .iter()
            .any(|(format_id, _)| *format_id == CF_LOCALE),
        "{CASE}: retained blocks do not include CF_LOCALE: {summary}"
    );
    assert_retained_restored_in(CASE, &restored, &retained);
    assert_retained_restore_order(CASE, &restored, &retained);
}

#[test]
fn identical_new_copy_under_new_sequence_is_captured() {
    const CASE: &str = "identical new copy under a new sequence is captured";
    const TEXT: &str = "Rappel identical new copy";

    let blocks = fixture::stable_text_blocks(TEXT);
    let OwnWrite {
        mut harness,
        retained,
    } = own_write_without_echo(CASE, TEXT, &blocks);

    let after_write = harness.fixture().snapshot(CASE);
    let write_sequence = after_write.sequence.unwrap_or_else(|| {
        panic!(
            "{CASE}: expected a clipboard sequence after the own write; {}",
            after_write.summary()
        )
    });

    harness.set_blocks(CASE, &blocks);
    let repeated = harness.fixture().snapshot(CASE);
    let new_sequence = repeated.sequence;
    let repeated_summary = repeated.summary();
    assert!(
        new_sequence.is_some(),
        "{CASE}: expected a clipboard sequence after setting the identical blocks again; write sequence: {write_sequence:?}, new sequence: {new_sequence:?}; {repeated_summary}"
    );
    assert!(
        new_sequence != Some(write_sequence),
        "{CASE}: setting the identical blocks again kept the write sequence; write sequence: {write_sequence:?}, new sequence: {new_sequence:?}; {repeated_summary}"
    );

    let new_capture = harness.await_capture(CASE);
    assert_text_capture(CASE, &new_capture, TEXT, &repeated);
    harness.await_wakes(CASE, 3);
    harness.assert_quiet(CASE, 3);

    assert_bundle_matches_snapshot(CASE, &new_capture, &repeated);
    assert_retained_restored_in(CASE, &repeated, &retained);
}
