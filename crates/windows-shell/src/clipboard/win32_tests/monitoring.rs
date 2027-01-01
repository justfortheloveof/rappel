//! Startup, copy ordering, quiet periods and restart monitoring behavior.

use rappel_core::SizeBudget;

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

    harness.set_blocks(CASE, &[(CF_UNICODETEXT, fixture::utf16_text_block(NEXT))]);
    harness.await_text_capture(CASE, NEXT, 1);
    harness.assert_quiet(CASE, 1);
}

#[test]
fn copies_capture_once_in_order_without_duplicates() {
    const CASE: &str = "copies capture once in order without duplicates";
    const TEXT_A: &str = "Rappel first copy";
    const TEXT_B: &str = "Rappel second copy";

    let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());

    harness.set_blocks(CASE, &[(CF_UNICODETEXT, fixture::utf16_text_block(TEXT_A))]);
    harness.await_text_capture(CASE, TEXT_A, 1);
    harness.assert_quiet(CASE, 1);

    harness.set_blocks(CASE, &[(CF_UNICODETEXT, fixture::utf16_text_block(TEXT_B))]);
    harness.await_text_capture(CASE, TEXT_B, 2);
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

    harness.set_blocks(
        CASE,
        &[(CF_UNICODETEXT, fixture::utf16_text_block(PREEXISTING))],
    );
    harness.restart(CASE, SizeBudget::default());
    harness.assert_quiet(CASE, 0);

    harness.set_blocks(CASE, &[(CF_UNICODETEXT, fixture::utf16_text_block(NEXT))]);
    harness.await_text_capture(CASE, NEXT, 1);
    harness.assert_quiet(CASE, 1);
}
