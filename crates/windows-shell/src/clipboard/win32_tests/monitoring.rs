//! Startup, copy ordering, quiet periods and restart monitoring behavior.

use rappel_core::{Kind, SizeBudget};

use super::fixture;
use super::harness::ShellHarness;
use super::{CF_UNICODETEXT, lock_suite};

#[test]
fn startup_skips_preexisting_content_and_captures_next_copy() {
    const CASE: &str = "startup skips preexisting content and captures next copy";
    const PREEXISTING: &str = "Rappel preexisting clipboard text";
    const NEXT: &str = "Rappel next clipboard text";

    let mut harness = ShellHarness::start_with_blocks(
        lock_suite(),
        SizeBudget::default(),
        CASE,
        &[(CF_UNICODETEXT, fixture::utf16_text_block(PREEXISTING))],
    );
    harness.assert_quiet(CASE, 0);

    harness
        .fixture()
        .set_block(CF_UNICODETEXT, &fixture::utf16_text_block(NEXT));
    let captured = harness.await_capture_and_wake(CASE, 1);
    let summary = harness.fixture().snapshot(CASE).summary();
    assert_eq!(
        captured.kind(),
        Kind::Text,
        "{CASE}: capture kind differs: {summary}"
    );
    assert_eq!(
        captured.display_text(),
        NEXT,
        "{CASE}: display text differs: {summary}"
    );
    harness.assert_quiet(CASE, 1);
}

#[test]
fn copies_capture_once_in_order_without_duplicates() {
    const CASE: &str = "copies capture once in order without duplicates";
    const TEXT_A: &str = "Rappel first copy";
    const TEXT_B: &str = "Rappel second copy";

    let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());

    harness
        .fixture()
        .set_block(CF_UNICODETEXT, &fixture::utf16_text_block(TEXT_A));
    let first = harness.await_capture_and_wake(CASE, 1);
    let first_summary = harness.fixture().snapshot(CASE).summary();
    assert_eq!(
        first.kind(),
        Kind::Text,
        "{CASE}: first capture kind differs: {first_summary}"
    );
    assert_eq!(
        first.display_text(),
        TEXT_A,
        "{CASE}: first display text differs: {first_summary}"
    );
    harness.assert_quiet(CASE, 1);

    harness
        .fixture()
        .set_block(CF_UNICODETEXT, &fixture::utf16_text_block(TEXT_B));
    let second = harness.await_capture_and_wake(CASE, 2);
    let second_summary = harness.fixture().snapshot(CASE).summary();
    assert_eq!(
        second.kind(),
        Kind::Text,
        "{CASE}: second capture kind differs: {second_summary}"
    );
    assert_eq!(
        second.display_text(),
        TEXT_B,
        "{CASE}: second display text differs: {second_summary}"
    );
    harness.assert_quiet(CASE, 2);
}

#[test]
fn shutdown_is_prompt_and_idempotent_and_restart_skips_preexisting_content() {
    const CASE: &str = "shutdown is prompt and idempotent and restart skips preexisting content";
    const PREEXISTING: &str = "Rappel content set while stopped";
    const NEXT: &str = "Rappel copy after restart";

    let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
    harness.shutdown_within_deadline(CASE);
    harness.shutdown_within_deadline(CASE);

    harness
        .fixture()
        .set_block(CF_UNICODETEXT, &fixture::utf16_text_block(PREEXISTING));
    harness.restart(CASE, SizeBudget::default());
    harness.assert_quiet(CASE, 0);

    harness
        .fixture()
        .set_block(CF_UNICODETEXT, &fixture::utf16_text_block(NEXT));
    let captured = harness.await_capture_and_wake(CASE, 1);
    let summary = harness.fixture().snapshot(CASE).summary();
    assert_eq!(
        captured.kind(),
        Kind::Text,
        "{CASE}: capture kind differs: {summary}"
    );
    assert_eq!(
        captured.display_text(),
        NEXT,
        "{CASE}: display text differs: {summary}"
    );
    harness.assert_quiet(CASE, 1);
}
