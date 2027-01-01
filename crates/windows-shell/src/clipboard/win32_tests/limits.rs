//! Size budget, format cap and Read ceiling limits.

use rappel_core::{FormatRole, Kind, Representation, RestoreOutcome, SizeBudget};

use super::fixture::{self, FixtureItem};
use super::harness::ShellHarness;
use super::{
    BlockCheck, assert_bytes_match, assert_representation_block, assert_retained_restored_in,
    assert_snapshot_block_bytes, bundle_representation, describe_bytes, expected_bytes,
    expected_label, expected_role, expected_size, lock_suite, retained_blocks, snapshot_format,
    write_and_await_accepted,
};

/// Asserts a captured representation records an unread oversized block.
fn assert_oversized_representation(
    case: &str,
    representation: &Representation,
    expected_label: &str,
    expected_size: u64,
    summary: &str,
) {
    let format_id = representation.format_id();
    assert_eq!(
        representation.label(),
        expected_label,
        "{case}: oversized format {format_id} label differs: {summary}"
    );
    assert_eq!(
        representation.role(),
        FormatRole::Content,
        "{case}: oversized format {format_id} role differs: {summary}"
    );
    assert_eq!(
        representation.size(),
        Some(expected_size),
        "{case}: oversized format {format_id} size differs: {summary}"
    );
    let bytes = representation.bytes();
    assert!(
        bytes.is_none(),
        "{case}: oversized format {format_id} recorded {}: {summary}",
        describe_bytes(bytes.map(|bytes| bytes.as_ref()))
    );
    assert!(
        !representation.is_retained(),
        "{case}: oversized format {format_id} was retained: {summary}"
    );
}

#[test]
fn size_budget_bounds_retention_and_restore() {
    const BUDGET: u64 = fixture::MIN_SIZE_BUDGET_BYTES;

    {
        const CASE: &str = "R-FI4 oversized block alone with minimum budget";
        let mut harness = ShellHarness::start(lock_suite(), SizeBudget::new(BUDGET));
        let large = harness.fixture().register_format("BudgetOversizeAlone");
        harness.set_items(
            CASE,
            &[FixtureItem::Pattern {
                format_id: large.id,
                length: fixture::LARGE_BLOCK_LEN,
            }],
        );

        let captured = harness.await_capture(CASE);
        let before = harness.fixture().snapshot(CASE);
        let summary = before.summary();
        let large_snapshot = snapshot_format(CASE, &before, large.id);
        assert_eq!(
            large_snapshot.size,
            Some(fixture::LARGE_BLOCK_LEN as u64),
            "{CASE}: clipboard size differs: {summary}"
        );

        let representation = bundle_representation(CASE, &captured, large.id, &summary);
        assert_oversized_representation(
            CASE,
            representation,
            &large.name,
            fixture::LARGE_BLOCK_LEN as u64,
            &summary,
        );
        assert!(
            !captured.is_restorable(),
            "{CASE}: all-oversized capture should be View-only: {summary}"
        );
        assert_eq!(
            captured.kind(),
            Kind::Other,
            "{CASE}: capture kind differs: {summary}"
        );

        let write_result = harness.write(captured);
        assert!(
            write_result.is_ok(),
            "{CASE}: write call failed: {write_result:?}; {summary}"
        );
        let outcome = harness.await_restore_outcome(CASE);
        assert_eq!(
            outcome,
            RestoreOutcome::Rejected,
            "{CASE}: restore outcome differs: {summary}"
        );

        let after = harness.fixture().snapshot(CASE);
        let after_summary = after.summary();
        assert_eq!(
            after.sequence, before.sequence,
            "{CASE}: rejected write changed clipboard sequence (before: {summary}; after: {after_summary})"
        );
        assert_eq!(
            after.formats, before.formats,
            "{CASE}: rejected write changed clipboard formats (before: {summary}; after: {after_summary})"
        );
    }

    {
        const CASE: &str = "R-FI4 oversized block beside small formats under minimum budget";
        const SMALL_LEN: usize = (BUDGET as usize) / 2;
        let mut harness = ShellHarness::start(lock_suite(), SizeBudget::new(BUDGET));
        let large = harness.fixture().register_format("BudgetOversizeMixed");
        let small_one = harness.fixture().register_format("BudgetSmallOne");
        let small_two = harness.fixture().register_format("BudgetSmallTwo");
        let small_one_bytes = vec![0x5A; SMALL_LEN];
        let small_two_bytes = vec![0xA5; SMALL_LEN];
        let items = [
            FixtureItem::Pattern {
                format_id: large.id,
                length: fixture::LARGE_BLOCK_LEN,
            },
            FixtureItem::Block {
                format_id: small_one.id,
                bytes: small_one_bytes.clone(),
            },
            FixtureItem::Block {
                format_id: small_two.id,
                bytes: small_two_bytes.clone(),
            },
        ];
        harness.set_items(CASE, &items);

        let captured = harness.await_capture(CASE);
        let snapshot = harness.fixture().snapshot(CASE);
        let summary = snapshot.summary();
        let large_representation = bundle_representation(CASE, &captured, large.id, &summary);
        assert_oversized_representation(
            CASE,
            large_representation,
            &large.name,
            fixture::LARGE_BLOCK_LEN as u64,
            &summary,
        );
        assert_snapshot_block_bytes(CASE, &snapshot, small_one.id, &small_one_bytes);
        assert_snapshot_block_bytes(CASE, &snapshot, small_two.id, &small_two_bytes);

        let small_one_check = BlockCheck {
            case: CASE,
            format_id: small_one.id,
            label: &small_one.name,
            bytes: &small_one_bytes,
            snapshot: &snapshot,
        };
        assert_representation_block(&captured, &small_one_check);
        let small_two_check = BlockCheck {
            case: CASE,
            format_id: small_two.id,
            label: &small_two.name,
            bytes: &small_two_bytes,
            snapshot: &snapshot,
        };
        assert_representation_block(&captured, &small_two_check);
        assert!(
            captured.is_restorable(),
            "{CASE}: capture with retained small formats should be restorable: {summary}"
        );

        let retained = retained_blocks(&captured);
        let expected_restored_ids: Vec<u32> =
            retained.iter().map(|(format_id, _)| *format_id).collect();
        write_and_await_accepted(CASE, &mut harness, captured, &snapshot);
        let restored = harness.fixture().snapshot(CASE);
        let restored_summary = restored.summary();
        let restored_ids: Vec<u32> = restored.formats.iter().map(|format| format.id).collect();
        assert_eq!(
            restored_ids, expected_restored_ids,
            "{CASE}: restore should write only retained formats: {restored_summary}"
        );
        assert_retained_restored_in(CASE, &restored, &retained);
    }

    {
        const CASE: &str = "R-FI4 set_size_budget applies to the next capture";
        let mut harness = ShellHarness::start(lock_suite(), SizeBudget::new(BUDGET));
        let large = harness.fixture().register_format("BudgetChanged");
        let items = [FixtureItem::Pattern {
            format_id: large.id,
            length: fixture::LARGE_BLOCK_LEN,
        }];

        harness.set_items(CASE, &items);
        let first = harness.await_capture(CASE);
        let first_snapshot = harness.fixture().snapshot(CASE);
        let first_summary = first_snapshot.summary();
        let first_representation = bundle_representation(CASE, &first, large.id, &first_summary);
        assert_oversized_representation(
            CASE,
            first_representation,
            &large.name,
            fixture::LARGE_BLOCK_LEN as u64,
            &first_summary,
        );
        assert!(
            !first.is_restorable(),
            "{CASE}: oversized capture under the original budget should be View-only: {first_summary}"
        );

        harness.set_size_budget(SizeBudget::new(BUDGET * 2));
        harness.set_items(CASE, &items);
        let second = harness.await_capture(CASE);
        let second_snapshot = harness.fixture().snapshot(CASE);
        let second_summary = second_snapshot.summary();
        let second_representation = bundle_representation(CASE, &second, large.id, &second_summary);
        assert_eq!(
            second_representation.label(),
            large.name,
            "{CASE}: changed-budget representation label differs: {second_summary}"
        );
        assert_eq!(
            second_representation.role(),
            FormatRole::Content,
            "{CASE}: changed-budget representation role differs: {second_summary}"
        );
        assert_eq!(
            second_representation.size(),
            Some(fixture::LARGE_BLOCK_LEN as u64),
            "{CASE}: changed-budget representation size differs: {second_summary}"
        );
        assert!(
            second_representation.is_retained(),
            "{CASE}: changed-budget representation was not retained: {second_summary}"
        );
        let bytes = second_representation.bytes().unwrap_or_else(|| {
            panic!("{CASE}: changed-budget representation has no bytes: {second_summary}")
        });
        assert_eq!(
            bytes.len(),
            fixture::LARGE_BLOCK_LEN,
            "{CASE}: changed-budget representation length differs: {second_summary}"
        );
        assert!(
            fixture::is_pattern_block(bytes),
            "{CASE}: changed-budget representation bytes do not match the fixture pattern: {second_summary}"
        );
        assert!(
            second.is_restorable(),
            "{CASE}: changed-budget capture should be restorable: {second_summary}"
        );

        let retained = retained_blocks(&second);
        write_and_await_accepted(CASE, &mut harness, second, &second_snapshot);
        let restored = harness.fixture().snapshot(CASE);
        assert_retained_restored_in(CASE, &restored, &retained);
    }
}

#[test]
fn format_cap_records_first_256_formats() {
    const CASE: &str = "R-FI5 300 distinct registered formats";
    const FORMAT_COUNT: usize = 300;
    const FORMAT_CAP: usize = 256;

    let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
    let blocks = fixture::distinct_registered_blocks(harness.fixture(), "FormatCap", FORMAT_COUNT);
    let raw_blocks: Vec<(u32, Vec<u8>)> = blocks
        .into_iter()
        .map(|block| (block.format.id, block.bytes))
        .collect();
    harness.set_blocks(CASE, &raw_blocks);

    let captured = harness.await_capture(CASE);
    let snapshot = harness.fixture().snapshot(CASE);
    let brief = snapshot.brief_summary();
    assert_eq!(
        snapshot.formats.len(),
        FORMAT_COUNT,
        "{CASE}: snapshot enumerated {} formats instead of {FORMAT_COUNT}: {brief}",
        snapshot.formats.len()
    );
    assert_eq!(
        captured.bundle().len(),
        FORMAT_CAP,
        "{CASE}: Bundle length differs (expected {FORMAT_CAP}, got {}): {brief}",
        captured.bundle().len()
    );

    for (index, format) in snapshot.formats.iter().take(FORMAT_CAP).enumerate() {
        let representation = captured
            .bundle()
            .get(index)
            .unwrap_or_else(|| panic!("{CASE}: Bundle is missing representation {index}: {brief}"));
        let role = expected_role(format);
        let expected_size = expected_size(format, role);
        let expected_bytes = expected_bytes(format, role);
        let context = format!(
            "{CASE}: representation {index} expected format 0x{:04X} ({:?}) but got 0x{:04X} ({})",
            format.id,
            format.name,
            representation.format_id(),
            representation.label()
        );
        assert_eq!(
            representation.format_id(),
            format.id,
            "{context}: format id differs: {brief}"
        );
        assert_eq!(
            representation.label(),
            expected_label(format),
            "{context}: label differs: {brief}"
        );
        assert_eq!(
            representation.role(),
            role,
            "{context}: role differs: {brief}"
        );
        assert_eq!(
            representation.size(),
            expected_size,
            "{context}: size differs: {brief}"
        );
        assert_bytes_match(
            &format!("{context}: bytes"),
            expected_bytes,
            representation.bytes().map(|bytes| bytes.as_ref()),
            &brief,
        );
        assert!(
            representation.is_retained(),
            "{context}: format was not retained: {brief}"
        );
        assert!(
            !representation.is_process_local_reference(),
            "{context}: format is marked process-local: {brief}"
        );
    }

    for format in snapshot.formats.iter().skip(FORMAT_CAP) {
        assert!(
            captured
                .bundle()
                .iter()
                .all(|representation| representation.format_id() != format.id),
            "{CASE}: format beyond the cap 0x{:04X} ({:?}) is present in the Bundle: {brief}",
            format.id,
            format.name
        );
    }
    assert!(
        captured.is_restorable(),
        "{CASE}: capture with retained formats should be restorable: {brief}"
    );
}

#[test]
fn read_ceiling_oversized_capture_and_write_rejection() {
    const CASE: &str = "R-FI6 READ_CEILING + 1 block";
    let oversize_len = fixture::OVER_READ_CEILING_LEN;
    assert_eq!(oversize_len, 134_217_729);

    let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
    let oversize = harness.fixture().register_format("ReadCeilingOversize");
    harness.set_items(
        CASE,
        &[FixtureItem::Pattern {
            format_id: oversize.id,
            length: oversize_len,
        }],
    );

    let captured = harness.await_capture(CASE);
    let before = harness.fixture().snapshot(CASE);
    let summary = before.summary();
    let oversize_snapshot = snapshot_format(CASE, &before, oversize.id);
    assert_eq!(
        oversize_snapshot.size,
        Some(oversize_len as u64),
        "{CASE}: clipboard size differs: {summary}"
    );
    assert!(
        oversize_snapshot.bytes.is_none(),
        "{CASE}: fixture snapshot must not read over the Read ceiling: {summary}"
    );
    assert_eq!(
        oversize_snapshot.lock_count,
        Some(0),
        "{CASE}: oversized block is locked after capture: {summary}"
    );

    let representation = bundle_representation(CASE, &captured, oversize.id, &summary);
    assert_oversized_representation(
        CASE,
        representation,
        &oversize.name,
        oversize_len as u64,
        &summary,
    );
    assert!(
        !captured.is_restorable(),
        "{CASE}: sole oversized content should be View-only: {summary}"
    );
    assert_eq!(
        captured.kind(),
        Kind::Other,
        "{CASE}: capture kind differs: {summary}"
    );

    let write_result = harness.write(captured);
    assert!(
        write_result.is_ok(),
        "{CASE}: write call failed: {write_result:?}; {summary}"
    );
    let outcome = harness.await_restore_outcome(CASE);
    assert_eq!(
        outcome,
        RestoreOutcome::Rejected,
        "{CASE}: restore outcome differs: {summary}"
    );

    let after = harness.fixture().snapshot(CASE);
    let after_summary = after.summary();
    assert_eq!(
        after.sequence, before.sequence,
        "{CASE}: rejected write changed clipboard sequence (before: {summary}; after: {after_summary})"
    );
    assert_eq!(
        after.formats, before.formats,
        "{CASE}: rejected write changed clipboard formats (before: {summary}; after: {after_summary})"
    );
}
