//! Clipboard read contention: retry after release and logging on exhaustion.

use std::time::{Duration, Instant};

use rappel_core::{RestoreOutcome, SizeBudget};

use super::super::timings::Timings;
use super::fixture;
use super::harness::{
    AdapterHarness, ShellHarness, TriggerMonitorPort, assert_single_error_event, describe_events,
};
use super::{
    EVENT_DEADLINE, SHUTDOWN_DEADLINE, assert_retained_restored_in, lock_suite, retained_blocks,
};

#[test]
fn read_contention_retries_and_captures_after_release() {
    const CASE: &str = "read contention retries and captures after release";
    const TEXT: &str = "Rappel clipboard text behind read contention";
    const HOLD: Duration = Duration::from_secs(1);

    let suite = lock_suite();
    let (port, trigger) = TriggerMonitorPort::new();
    let mut harness = AdapterHarness::start(CASE, &suite, Timings::default(), port);
    harness.set_blocks(CASE, &fixture::sequence_stable_text_blocks(TEXT));

    let holder = fixture::ContentionHolder::start(HOLD);
    let hold_started = Instant::now();
    if let Err(error) = holder.wait_until_holding(EVENT_DEADLINE) {
        let elapsed = hold_started.elapsed();
        let state = harness.state_summary();
        let holder_summary = holder.summary();
        let trigger_summary = trigger.summary();
        panic!(
            "{CASE}: failed after {:.3}s waiting for the clipboard contention holder to hold (deadline {:.3}s): {error}; harness: {state}; holder: {holder_summary}; trigger monitor: {trigger_summary}",
            elapsed.as_secs_f64(),
            EVENT_DEADLINE.as_secs_f64(),
        );
    }

    let triggered = Instant::now();
    trigger.trigger_changed();
    harness.assert_quiet(CASE, 0);
    harness.await_text_capture(CASE, TEXT, 1);
    let elapsed = triggered.elapsed();
    let minimum = HOLD - Duration::from_millis(250);
    if elapsed < minimum || elapsed >= EVENT_DEADLINE {
        let state = harness.state_summary();
        let holder_summary = holder.summary();
        let trigger_summary = trigger.summary();
        panic!(
            "{CASE}: expected the capture after contention release between {:.3}s and {:.3}s after the trigger, took {:.3}s; harness: {state}; holder: {holder_summary}; trigger monitor: {trigger_summary}",
            minimum.as_secs_f64(),
            EVENT_DEADLINE.as_secs_f64(),
            elapsed.as_secs_f64(),
        );
    }

    let drop_elapsed = harness.drop_adapter();
    if drop_elapsed >= SHUTDOWN_DEADLINE {
        let state = harness.state_summary();
        let holder_summary = holder.summary();
        let trigger_summary = trigger.summary();
        panic!(
            "{CASE}: dropping the adapter took {:.3}s, exceeding the {:.3}s deadline; harness: {state}; holder: {holder_summary}; trigger monitor: {trigger_summary}",
            drop_elapsed.as_secs_f64(),
            SHUTDOWN_DEADLINE.as_secs_f64(),
        );
    }

    let events = harness.events();
    if !events.is_empty() {
        let state = harness.state_summary();
        let holder_summary = holder.summary();
        let trigger_summary = trigger.summary();
        panic!(
            "{CASE}: expected no recorded log events, found [{}]; harness: {state}; holder: {holder_summary}; trigger monitor: {trigger_summary}",
            describe_events(&events, None),
        );
    }
}

#[test]
fn read_contention_exhaustion_logs_once_and_recovers_after_release() {
    const CASE: &str = "read contention exhaustion logs once and recovers after release";
    const HELD_TEXT: &str = "Rappel clipboard text held during contention";
    const NEW_TEXT: &str = "Rappel clipboard text captured after contention";
    const UNREADABLE_MESSAGE: &str = "clipboard copy could not be read";
    const HOLD: Duration = Duration::from_secs(3);

    let suite = lock_suite();
    let timings = Timings {
        read_retry_delays: [
            Duration::from_millis(10),
            Duration::from_millis(20),
            Duration::from_millis(40),
        ],
        ..Timings::default()
    };
    let (port, trigger) = TriggerMonitorPort::new();
    let mut harness = AdapterHarness::start(CASE, &suite, timings, port);
    harness.set_blocks(CASE, &fixture::sequence_stable_text_blocks(HELD_TEXT));

    let holder = fixture::ContentionHolder::start(HOLD);
    let hold_started = Instant::now();
    if let Err(error) = holder.wait_until_holding(EVENT_DEADLINE) {
        let elapsed = hold_started.elapsed();
        let state = harness.state_summary();
        let holder_summary = holder.summary();
        let trigger_summary = trigger.summary();
        panic!(
            "{CASE}: failed after {:.3}s waiting for the clipboard contention holder to hold (deadline {:.3}s): {error}; harness: {state}; holder: {holder_summary}; trigger monitor: {trigger_summary}",
            elapsed.as_secs_f64(),
            EVENT_DEADLINE.as_secs_f64(),
        );
    }

    let triggered = Instant::now();
    trigger.trigger_changed();
    harness.await_events(CASE, "the unreadable-copy log", |events| {
        events
            .iter()
            .any(|event| event.message == UNREADABLE_MESSAGE)
    });
    let elapsed = triggered.elapsed();

    harness.assert_quiet(CASE, 0);

    let holder_before_release = holder.summary();
    drop(holder);
    let events = harness.events();
    let context = format!(
        "after {:.3}s from the trigger; harness: {}; holder: {}; trigger monitor: {}",
        elapsed.as_secs_f64(),
        harness.state_summary(),
        holder_before_release,
        trigger.summary(),
    );
    assert_single_error_event(CASE, &events, UNREADABLE_MESSAGE, HELD_TEXT, &context);

    harness.set_blocks(CASE, &fixture::sequence_stable_text_blocks(NEW_TEXT));
    trigger.trigger_changed();
    harness.await_text_capture(CASE, NEW_TEXT, 1);

    let events = harness.events();
    let after_recovery = format!(
        "after release and recovery; harness: {}; holder: {} (before release); trigger monitor: {}",
        harness.state_summary(),
        holder_before_release,
        trigger.summary(),
    );
    assert_single_error_event(CASE, &events, UNREADABLE_MESSAGE, NEW_TEXT, &after_recovery);

    let drop_elapsed = harness.drop_adapter();
    if drop_elapsed >= SHUTDOWN_DEADLINE {
        let state = harness.state_summary();
        let trigger_summary = trigger.summary();
        panic!(
            "{CASE}: dropping the adapter took {:.3}s, exceeding the {:.3}s deadline; harness: {state}; holder: {holder_before_release} (before release); trigger monitor: {trigger_summary}",
            drop_elapsed.as_secs_f64(),
            SHUTDOWN_DEADLINE.as_secs_f64(),
        );
    }

    let events = harness.events();
    let after_shutdown = format!(
        "after shutdown; harness: {}; holder: {} (before release); trigger monitor: {}",
        harness.state_summary(),
        holder_before_release,
        trigger.summary(),
    );
    assert_single_error_event(CASE, &events, UNREADABLE_MESSAGE, NEW_TEXT, &after_shutdown);
}

#[test]
fn write_contention_restore_succeeds_after_release() {
    const CASE: &str = "write contention restore succeeds after release";
    const TEXT: &str = "Rappel clipboard text behind write contention";
    const HOLD: Duration = Duration::from_millis(50);

    let suite = lock_suite();
    let mut harness = ShellHarness::start(suite, SizeBudget::default());
    harness.set_blocks(CASE, &fixture::sequence_stable_text_blocks(TEXT));
    let captured = harness.await_text_capture(CASE, TEXT, 1);
    let retained = retained_blocks(&captured);

    let holder = fixture::ContentionHolder::start(HOLD);
    let hold_started = Instant::now();
    if let Err(error) = holder.wait_until_holding(EVENT_DEADLINE) {
        let elapsed = hold_started.elapsed();
        let state = harness.state_summary();
        let holder_summary = holder.summary();
        panic!(
            "{CASE}: failed after {:.3}s waiting for the clipboard contention holder to hold (deadline {:.3}s): {error}; harness: {state}; holder: {holder_summary}",
            elapsed.as_secs_f64(),
            EVENT_DEADLINE.as_secs_f64(),
        );
    }

    let write_result = harness.write(captured);
    assert!(
        write_result.is_ok(),
        "{CASE}: write call failed: {write_result:?}; harness: {}; holder: {}",
        harness.state_summary(),
        holder.summary(),
    );

    let restore_started = Instant::now();
    let outcome = harness.await_restore_outcome(CASE);
    let restore_elapsed = restore_started.elapsed();
    assert_eq!(
        outcome,
        RestoreOutcome::Accepted,
        "{CASE}: restore outcome differs after {:.3}s (deadline {:.3}s); harness: {}; holder: {}; events: [{}]",
        restore_elapsed.as_secs_f64(),
        EVENT_DEADLINE.as_secs_f64(),
        harness.state_summary(),
        holder.summary(),
        describe_events(&harness.events(), None),
    );

    drop(holder);

    let restored = harness.fixture().snapshot(CASE);
    assert_retained_restored_in(CASE, &restored, &retained);
}

#[test]
fn write_open_failure_logs_once_and_recovers_after_release() {
    const CASE: &str = "write open failure logs once and recovers after release";
    const TEXT: &str = "Rappel clipboard text behind write contention failure";
    const OPEN_FAILURE_MESSAGE: &str = "clipboard restore could not open the clipboard";
    const HOLD: Duration = Duration::from_secs(1);

    let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
    harness.set_blocks(CASE, &fixture::sequence_stable_text_blocks(TEXT));
    let captured = harness.await_text_capture(CASE, TEXT, 1);
    let content = captured.clone();
    let before = harness.fixture().snapshot(CASE);
    let before_summary = before.summary();

    let holder = fixture::ContentionHolder::start(HOLD);
    let hold_started = Instant::now();
    if let Err(error) = holder.wait_until_holding(EVENT_DEADLINE) {
        let elapsed = hold_started.elapsed();
        let state = harness.state_summary();
        let holder_summary = holder.summary();
        panic!(
            "{CASE}: failed after {:.3}s waiting for the clipboard contention holder to hold (deadline {:.3}s): {error}; harness: {state}; holder: {holder_summary}",
            elapsed.as_secs_f64(),
            EVENT_DEADLINE.as_secs_f64(),
        );
    }

    let write_result = harness.write(captured);
    assert!(
        write_result.is_ok(),
        "{CASE}: write call failed: {write_result:?}; harness: {}; holder: {}",
        harness.state_summary(),
        holder.summary(),
    );

    let restore_started = Instant::now();
    let outcome = harness.await_restore_outcome(CASE);
    let restore_elapsed = restore_started.elapsed();
    let holder_summary = holder.summary();
    let context = format!(
        "after {:.3}s waiting for the restore outcome (deadline {:.3}s); harness: {}; holder: {}",
        restore_elapsed.as_secs_f64(),
        EVENT_DEADLINE.as_secs_f64(),
        harness.state_summary(),
        holder_summary,
    );
    assert_eq!(
        outcome,
        RestoreOutcome::Rejected,
        "{CASE}: restore outcome differs; {context}; events: [{}]",
        describe_events(&harness.events(), Some(OPEN_FAILURE_MESSAGE)),
    );
    let events = harness.events();
    assert_single_error_event(CASE, &events, OPEN_FAILURE_MESSAGE, TEXT, &context);

    drop(holder);

    let after = harness.fixture().snapshot(CASE);
    let after_summary = after.summary();
    assert_eq!(
        after.sequence, before.sequence,
        "{CASE}: rejected write changed clipboard sequence (before: {before_summary}; after: {after_summary})",
    );
    assert_eq!(
        after.formats, before.formats,
        "{CASE}: rejected write changed clipboard formats (before: {before_summary}; after: {after_summary})",
    );

    let write_result = harness.write(content);
    assert!(
        write_result.is_ok(),
        "{CASE}: recovery write call failed: {write_result:?}; harness: {}; clipboard before: {before_summary}; clipboard after rejected write: {after_summary}",
        harness.state_summary(),
    );
    let outcome = harness.await_restore_outcome(CASE);
    let recovery_context = format!(
        "after recovery write; harness: {}; holder: {} (before release); clipboard before: {before_summary}; clipboard after rejected write: {after_summary}",
        harness.state_summary(),
        holder_summary,
    );
    assert_eq!(
        outcome,
        RestoreOutcome::Accepted,
        "{CASE}: recovery restore outcome differs; {recovery_context}; events: [{}]",
        describe_events(&harness.events(), Some(OPEN_FAILURE_MESSAGE)),
    );
    let events = harness.events();
    assert_single_error_event(CASE, &events, OPEN_FAILURE_MESSAGE, TEXT, &recovery_context);

    harness.shutdown_within_deadline(CASE);
    let events = harness.events();
    let shutdown_context = format!(
        "after shutdown; harness: {}; holder: {} (before release)",
        harness.state_summary(),
        holder_summary,
    );
    assert_single_error_event(CASE, &events, OPEN_FAILURE_MESSAGE, TEXT, &shutdown_context);
}
