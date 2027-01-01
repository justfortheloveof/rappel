//! Denied-handle fidelity, handle-only View-only and capture purity.

use rappel_core::{Kind, SizeBudget};

use super::super::platform::Win32MonitorPort;
use super::super::timings::Timings;
use super::fixture::{self, FixtureItem, PaletteAttempt};
use super::harness::{AdapterHarness, BlockingObserver, ShellHarness};
use super::{
    CF_BITMAP, CF_DIB, CF_DIBV5, CF_PALETTE, CF_UNICODETEXT, EVENT_DEADLINE,
    assert_bundle_matches_snapshot, assert_bytes_match, assert_denied_representation,
    assert_denied_snapshot_format, assert_retained_restored, assert_snapshot_block_bytes,
    bundle_representation, lock_suite, retained_blocks, write_and_await_accepted,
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

        assert_denied_snapshot_format(case, &snapshot, CF_BITMAP, "clipboard");
        for (format_id, bytes) in &content_blocks {
            assert_snapshot_block_bytes(case, &snapshot, *format_id, bytes);
        }
        assert_bundle_matches_snapshot(case, &captured, &snapshot);

        let representation = bundle_representation(case, &captured, CF_BITMAP, &summary);
        assert_denied_representation(case, representation, &summary);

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
    assert_denied_snapshot_format(CASE, &snapshot, CF_PALETTE, "clipboard");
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
        assert_denied_representation(CASE, representation, &summary);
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
    let (observer, control) = BlockingObserver::new();
    let suite = lock_suite();
    let mut harness = AdapterHarness::start_with_observer(
        CASE,
        &suite,
        Timings::default(),
        Win32MonitorPort,
        observer,
    );
    let _gate_release_guard = control.clone();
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
    if !control.wait_until_blocked(EVENT_DEADLINE) {
        let state = harness.state_summary();
        panic!(
            "{CASE}: timed out after {:.3}s waiting for the capture observer to block before the before snapshot; {state}",
            EVENT_DEADLINE.as_secs_f64()
        );
    }
    let before = harness.fixture().snapshot(CASE);
    control.release();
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
        assert_denied_snapshot_format(CASE, snapshot, CF_BITMAP, label);
    }

    assert_bundle_matches_snapshot(CASE, &captured, &after);
    let bitmap = bundle_representation(CASE, &captured, CF_BITMAP, &after_summary);
    assert_denied_representation(CASE, bitmap, &after_summary);

    if let Err(error) = harness.fixture().try_open() {
        panic!(
            "{CASE}: clipboard did not reopen after capture: {error}; snapshot: {after_summary}"
        );
    }
}
