//! Denied-handle fidelity, handle-only View-only and capture purity.

use rappel_core::{FormatRole, Kind, SizeBudget};

use super::fixture::{self, FixtureItem, PaletteAttempt};
use super::harness::ShellHarness;
use super::{
    CF_BITMAP, CF_DIB, CF_DIBV5, CF_PALETTE, CF_UNICODETEXT, assert_bundle_matches_snapshot,
    assert_bytes_match, assert_retained_restored, assert_snapshot_block_bytes,
    bundle_representation, lock_suite, retained_blocks, snapshot_format, write_and_await_accepted,
};

#[test]
fn denied_bitmap_handle_capture_and_restore() {
    let dib = fixture::dib_bottom_up(4, 3);
    let dibv5 = fixture::dibv5(5, 4);
    let cases = [
        ("CF_BITMAP alone", Vec::new()),
        ("CF_BITMAP beside CF_DIB", vec![(CF_DIB, dib)]),
        ("CF_BITMAP beside CF_DIBV5", vec![(CF_DIBV5, dibv5)]),
    ];

    for (case, content_blocks) in cases {
        let mut items: Vec<FixtureItem> = content_blocks
            .iter()
            .map(|(format_id, bytes)| FixtureItem::Block {
                format_id: *format_id,
                bytes: bytes.clone(),
            })
            .collect();
        items.push(FixtureItem::Bitmap);

        let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
        harness.set_items(case, &items);
        let captured = harness.await_capture(case);
        let snapshot = harness.fixture().snapshot(case);
        let summary = snapshot.summary();

        let bitmap = snapshot_format(case, &snapshot, CF_BITMAP);
        assert!(
            bitmap.denied,
            "{case}: snapshot CF_BITMAP is not denied: {summary}"
        );
        assert!(
            bitmap.size.is_none() && bitmap.lock_count.is_none() && bitmap.bytes.is_none(),
            "{case}: snapshot CF_BITMAP has metadata or bytes: {summary}"
        );
        for (format_id, bytes) in &content_blocks {
            assert_snapshot_block_bytes(case, &snapshot, *format_id, bytes);
        }
        assert_bundle_matches_snapshot(case, &captured, &snapshot);

        let representation = bundle_representation(case, &captured, CF_BITMAP, &summary);
        assert_eq!(
            representation.role(),
            FormatRole::Denied,
            "{case}: CF_BITMAP role differs: {summary}"
        );
        assert_eq!(
            representation.size(),
            None,
            "{case}: CF_BITMAP size differs: {summary}"
        );
        assert!(
            representation.bytes().is_none(),
            "{case}: CF_BITMAP has bytes: {summary}"
        );
        assert!(
            !representation.is_retained(),
            "{case}: CF_BITMAP was retained: {summary}"
        );

        let retained = retained_blocks(&captured);
        assert!(
            !retained
                .iter()
                .any(|(format_id, _)| *format_id == CF_BITMAP),
            "{case}: retained blocks contain CF_BITMAP: {summary}"
        );

        let has_readable_content = snapshot.formats.iter().any(|format| {
            !format.denied && format.bytes.as_ref().is_some_and(|bytes| !bytes.is_empty())
        });
        if has_readable_content {
            assert!(
                captured.is_restorable(),
                "{case}: capture with readable content is not restorable: {summary}"
            );
            write_and_await_accepted(case, &mut harness, captured, &snapshot);
            assert_retained_restored(case, &harness, &retained);
        }
    }
}

#[test]
fn handle_only_view_only_when_constructible() {
    const CASE: &str = "CF_PALETTE handle-only view-only";
    let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
    let attempt = match harness.fixture().try_set_palette_only() {
        Ok(attempt) => attempt,
        Err(error) => {
            panic!("{CASE}: could not open or empty clipboard for palette attempt: {error}")
        }
    };
    match attempt {
        PaletteAttempt::Rejected(reason) => {
            eprintln!(
                "{CASE}: known limit: CF_PALETTE could not be set on the clipboard ({reason}); \
                 skipping handle-only view-only assertions"
            );
            return;
        }
        PaletteAttempt::Set => {}
    }

    let snapshot = harness.fixture().snapshot(CASE);
    let summary = snapshot.summary();
    let denied_only = snapshot.formats.iter().all(|format| format.denied)
        && snapshot
            .formats
            .iter()
            .any(|format| format.id == CF_PALETTE);
    if !denied_only {
        eprintln!(
            "{CASE}: known limit: CF_PALETTE produced a clipboard state with non-denied \
             formats; skipping handle-only view-only assertions: {summary}"
        );
        return;
    }

    let captured = harness.await_capture(CASE);
    let palette = snapshot_format(CASE, &snapshot, CF_PALETTE);
    assert!(
        palette.denied
            && palette.size.is_none()
            && palette.lock_count.is_none()
            && palette.bytes.is_none(),
        "{CASE}: snapshot CF_PALETTE is not a denied handle without metadata: {summary}"
    );
    assert!(
        !captured.is_restorable(),
        "{CASE}: handle-only capture should be view-only: {summary}"
    );
    assert_eq!(
        captured.kind(),
        Kind::Other,
        "{CASE}: capture kind differs: {summary}"
    );
    assert!(
        !captured.bundle().is_empty(),
        "{CASE}: Bundle has no representation: {summary}"
    );
    for representation in captured.bundle().iter() {
        assert_eq!(
            representation.role(),
            FormatRole::Denied,
            "{CASE}: representation format {} has non-denied role: {summary}",
            representation.format_id()
        );
        assert_eq!(
            representation.size(),
            None,
            "{CASE}: representation format {} has a size: {summary}",
            representation.format_id()
        );
        assert!(
            representation.bytes().is_none(),
            "{CASE}: representation format {} has bytes: {summary}",
            representation.format_id()
        );
        assert!(
            !representation.is_retained(),
            "{CASE}: representation format {} was retained: {summary}",
            representation.format_id()
        );
    }
    assert_bundle_matches_snapshot(CASE, &captured, &snapshot);
    if snapshot.formats.len() == 1 {
        assert_eq!(
            captured.display_text(),
            "CF_PALETTE",
            "{CASE}: display text differs: {summary}"
        );
    }
}

#[test]
fn capture_purity_preserves_clipboard_and_locks() {
    const CASE: &str = "capture purity with mixed formats and bitmap";
    let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
    let custom = harness.fixture().register_format("CapturePurityCustom");
    let text_block = fixture::utf16_text_block("Rappel capture purity");
    let dib_block = fixture::dib_bottom_up(4, 3);
    let custom_block = b"capture purity registered payload".to_vec();

    let items = vec![
        FixtureItem::Block {
            format_id: CF_UNICODETEXT,
            bytes: text_block.clone(),
        },
        FixtureItem::Block {
            format_id: CF_DIB,
            bytes: dib_block.clone(),
        },
        FixtureItem::Block {
            format_id: custom.id,
            bytes: custom_block.clone(),
        },
        FixtureItem::Bitmap,
    ];
    harness.set_items(CASE, &items);
    let before = harness.fixture().snapshot(CASE);
    let captured = harness.await_capture(CASE);
    let after = harness.fixture().snapshot(CASE);
    let before_summary = before.summary();
    let after_summary = after.summary();
    let both_summaries = format!("before: {before_summary}; after: {after_summary}");

    assert_eq!(
        after.sequence, before.sequence,
        "{CASE}: capture changed clipboard sequence: {both_summaries}"
    );
    assert_eq!(
        after.formats.len(),
        before.formats.len(),
        "{CASE}: capture changed clipboard format count: {both_summaries}"
    );
    for (index, (before_format, after_format)) in
        before.formats.iter().zip(&after.formats).enumerate()
    {
        let context = format!(
            "{CASE}: format {index} (id 0x{:04X}) changed during capture",
            before_format.id
        );
        assert_eq!(
            after_format.id, before_format.id,
            "{context}: id differs: {both_summaries}"
        );
        assert_eq!(
            after_format.name, before_format.name,
            "{context}: name differs: {both_summaries}"
        );
        assert_eq!(
            after_format.size, before_format.size,
            "{context}: size differs: {both_summaries}"
        );
        assert_eq!(
            after_format.denied, before_format.denied,
            "{context}: denied flag differs: {both_summaries}"
        );
        assert_bytes_match(
            &format!("{context}: bytes"),
            before_format.bytes.as_deref(),
            after_format.bytes.as_deref(),
            &both_summaries,
        );
    }

    for (format_id, bytes) in [
        (CF_UNICODETEXT, text_block.as_slice()),
        (CF_DIB, dib_block.as_slice()),
        (custom.id, custom_block.as_slice()),
    ] {
        assert_snapshot_block_bytes(CASE, &before, format_id, bytes);
        assert_snapshot_block_bytes(CASE, &after, format_id, bytes);
    }

    let mut non_denied_checked = 0usize;
    for format in &after.formats {
        if format.denied {
            assert!(
                format.lock_count.is_none() && format.size.is_none() && format.bytes.is_none(),
                "{CASE}: denied format {} has metadata or bytes: {after_summary}",
                format.id
            );
        } else {
            assert_eq!(
                format.lock_count,
                Some(0),
                "{CASE}: format {} has nonzero or missing lock count: {after_summary}",
                format.id
            );
            non_denied_checked += 1;
        }
    }
    assert!(
        non_denied_checked > 0,
        "{CASE}: snapshot has no non-denied formats to check: {after_summary}"
    );

    for (label, snapshot) in [("before", &before), ("after", &after)] {
        let bitmap = snapshot_format(CASE, snapshot, CF_BITMAP);
        assert!(
            bitmap.denied
                && bitmap.size.is_none()
                && bitmap.lock_count.is_none()
                && bitmap.bytes.is_none(),
            "{CASE}: {label} snapshot CF_BITMAP is not a bare denied handle: {}",
            snapshot.summary()
        );
    }

    assert_bundle_matches_snapshot(CASE, &captured, &after);
    let bitmap = bundle_representation(CASE, &captured, CF_BITMAP, &after_summary);
    assert_eq!(
        bitmap.role(),
        FormatRole::Denied,
        "{CASE}: CF_BITMAP role differs: {after_summary}"
    );
    assert_eq!(
        bitmap.size(),
        None,
        "{CASE}: CF_BITMAP size differs: {after_summary}"
    );
    assert!(
        bitmap.bytes().is_none(),
        "{CASE}: CF_BITMAP has bytes: {after_summary}"
    );
    assert!(
        !bitmap.is_retained(),
        "{CASE}: CF_BITMAP was retained: {after_summary}"
    );

    if let Err(error) = harness.fixture().try_open() {
        panic!(
            "{CASE}: clipboard did not reopen after capture: {error}; snapshot: {after_summary}"
        );
    }
}
