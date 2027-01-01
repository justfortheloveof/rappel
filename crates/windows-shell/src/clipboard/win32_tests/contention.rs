//! Clipboard contention: reads and writes after release, exhaustion and open failures.

use std::time::{Duration, Instant};

use rappel_core::{CapturedContent, RestoreOutcome, SizeBudget};

use super::super::platform::Win32MonitorPort;
use super::super::timings::Timings;
use super::fixture;
use super::harness::{
    AdapterHarness, FailingWriter, ShellHarness, TriggerMonitorPort,
    assert_restore_write_failure_events, assert_single_error_event, describe_events,
};
use super::{
    EVENT_DEADLINE, SHUTDOWN_DEADLINE, assert_bundle_matches_snapshot, assert_retained_restored,
    describe_bytes, lock_suite, retained_blocks,
};

/// Starts a holder, waits until it owns the clipboard, then queues `content`.
fn write_while_holding(
    case: &str,
    harness: &ShellHarness,
    hold: Duration,
    content: CapturedContent,
) -> fixture::ContentionHolder {
    let holder = fixture::ContentionHolder::start(hold);
    let started = Instant::now();
    if let Err(error) = holder.wait_until_holding(EVENT_DEADLINE) {
        let elapsed = started.elapsed();
        let state = harness.state_summary();
        let holder_summary = holder.summary();
        panic!(
            "{case}: failed after {:.3}s waiting for the clipboard contention holder to hold (deadline {:.3}s): {error}; harness: {state}; holder: {holder_summary}",
            elapsed.as_secs_f64(),
            EVENT_DEADLINE.as_secs_f64(),
        );
    }
    if let Err(error) = harness.write(content) {
        let state = harness.state_summary();
        let holder_summary = holder.summary();
        panic!("{case}: write call failed: {error:?}; harness: {state}; holder: {holder_summary}");
    }
    holder
}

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

    let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
    harness.set_blocks(CASE, &fixture::sequence_stable_text_blocks(TEXT));
    let captured = harness.await_text_capture(CASE, TEXT, 1);
    let retained = retained_blocks(&captured);

    let holder = write_while_holding(CASE, &harness, HOLD, captured);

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

    assert_retained_restored(CASE, &harness, &retained);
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
    let captured_for_recovery = captured.clone();
    let before = harness.fixture().snapshot(CASE);
    let before_summary = before.summary();

    let holder = write_while_holding(CASE, &harness, HOLD, captured);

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

    let write_result = harness.write(captured_for_recovery);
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

fn assert_snapshot_blocks(
    case: &str,
    context: &str,
    snapshot: &fixture::Snapshot,
    expected: &[(u32, &[u8])],
) {
    let summary = snapshot.summary();
    let actual_ids: Vec<u32> = snapshot.formats.iter().map(|format| format.id).collect();
    let expected_ids: Vec<u32> = expected.iter().map(|&(format_id, _)| format_id).collect();
    assert_eq!(
        actual_ids, expected_ids,
        "{case}: {context}: clipboard formats differ; {summary}"
    );
    for (format, &(format_id, expected_bytes)) in snapshot.formats.iter().zip(expected) {
        let actual = format.bytes.as_deref();
        if actual == Some(expected_bytes) {
            continue;
        }
        panic!(
            "{case}: {context}: format {format_id} bytes differ (expected {} bytes, got {}); {summary}",
            expected_bytes.len(),
            describe_bytes(actual),
        );
    }
}

#[test]
fn failing_writer_restore_handles_partial_and_all_failed_writes() {
    const PARTIAL_CASE: &str = "failing writer restore handles a partial failed write";
    const ALL_FAIL_CASE: &str = "failing writer restore handles all failed writes";
    const FIRST_PAYLOAD: &str = "Rappel partial restore first format payload";
    const FAILED_PAYLOAD: &str = "Rappel partial restore failed format payload";
    const LAST_PAYLOAD: &str = "Rappel partial restore last format payload";
    const ALL_FIRST_PAYLOAD: &str = "Rappel all failed restore first format payload";
    const ALL_SECOND_PAYLOAD: &str = "Rappel all failed restore second format payload";
    const ALL_THIRD_PAYLOAD: &str = "Rappel all failed restore third format payload";

    let suite = lock_suite();

    {
        let first = fixture::register_format("RestorePartialFirst");
        let failed = fixture::register_format("RestorePartialFailed");
        let last = fixture::register_format("RestorePartialLast");
        let blocks = vec![
            (first.id, FIRST_PAYLOAD.as_bytes().to_vec()),
            (failed.id, FAILED_PAYLOAD.as_bytes().to_vec()),
            (last.id, LAST_PAYLOAD.as_bytes().to_vec()),
        ];
        let payloads = [FIRST_PAYLOAD, FAILED_PAYLOAD, LAST_PAYLOAD];
        let mut harness = AdapterHarness::start_with_writer(
            PARTIAL_CASE,
            &suite,
            Timings::default(),
            Win32MonitorPort,
            FailingWriter::failing_one(failed.id),
        );

        harness.set_blocks(PARTIAL_CASE, &blocks);
        harness.await_wakes(PARTIAL_CASE, 1);
        let captured = harness.await_capture(PARTIAL_CASE);

        let write_started = Instant::now();
        if let Err(error) = harness.write(captured) {
            let elapsed = write_started.elapsed();
            let events = harness.events();
            panic!(
                "{PARTIAL_CASE}: write call failed after {:.3}s (deadline {:.3}s): {error}; harness: {}; events: [{}]",
                elapsed.as_secs_f64(),
                EVENT_DEADLINE.as_secs_f64(),
                harness.state_summary(),
                describe_events(&events, None),
            );
        }
        let outcome = harness.await_restore_outcome(PARTIAL_CASE);
        let restore_elapsed = write_started.elapsed();
        harness.await_wakes(PARTIAL_CASE, 2);
        let events = harness.events();
        let restore_context = format!(
            "after {:.3}s waiting for the restore outcome (deadline {:.3}s); harness: {}",
            restore_elapsed.as_secs_f64(),
            EVENT_DEADLINE.as_secs_f64(),
            harness.state_summary(),
        );
        if outcome != RestoreOutcome::Accepted {
            panic!(
                "{PARTIAL_CASE}: expected an Accepted restore outcome; {restore_context}; events: [{}]",
                describe_events(&events, None),
            );
        }
        assert_restore_write_failure_events(
            PARTIAL_CASE,
            &events,
            &[failed.id],
            &payloads,
            &restore_context,
        );
        harness.assert_quiet(PARTIAL_CASE, 2);

        let restored = harness.fixture().snapshot(PARTIAL_CASE);
        let expected_restored: Vec<(u32, &[u8])> = blocks
            .iter()
            .filter(|(format_id, _)| *format_id != failed.id)
            .map(|(format_id, bytes)| (*format_id, bytes.as_slice()))
            .collect();
        assert_snapshot_blocks(
            PARTIAL_CASE,
            "after the partial restore",
            &restored,
            &expected_restored,
        );

        let previous_sequence = restored.sequence;
        harness.set_blocks(PARTIAL_CASE, &blocks);
        let new_sequence = harness.fixture().sequence();
        if new_sequence.is_none() || new_sequence == previous_sequence {
            let events = harness.events();
            panic!(
                "{PARTIAL_CASE}: expected a new Some clipboard sequence after setting the blocks again; previous sequence: {previous_sequence:?}, new sequence: {new_sequence:?}; harness: {}; events: [{}]",
                harness.state_summary(),
                describe_events(&events, None),
            );
        }
        harness.await_wakes(PARTIAL_CASE, 3);
        let recaptured = harness.await_capture(PARTIAL_CASE);
        harness.assert_quiet(PARTIAL_CASE, 3);
        let repeated = harness.fixture().snapshot(PARTIAL_CASE);
        assert_bundle_matches_snapshot(PARTIAL_CASE, &recaptured, &repeated);

        let drop_elapsed = harness.drop_adapter();
        let state = harness.state_summary();
        let events = harness.events();
        if drop_elapsed >= SHUTDOWN_DEADLINE {
            panic!(
                "{PARTIAL_CASE}: dropping the adapter took {:.3}s, exceeding the {:.3}s deadline; harness: {state}; events: [{}]",
                drop_elapsed.as_secs_f64(),
                SHUTDOWN_DEADLINE.as_secs_f64(),
                describe_events(&events, None),
            );
        }
        let shutdown_context = format!(
            "after shutdown in {:.3}s (deadline {:.3}s); harness: {state}",
            drop_elapsed.as_secs_f64(),
            SHUTDOWN_DEADLINE.as_secs_f64(),
        );
        assert_restore_write_failure_events(
            PARTIAL_CASE,
            &events,
            &[failed.id],
            &payloads,
            &shutdown_context,
        );
    }

    {
        let first = fixture::register_format("RestoreAllFailFirst");
        let second = fixture::register_format("RestoreAllFailSecond");
        let third = fixture::register_format("RestoreAllFailThird");
        let blocks = vec![
            (first.id, ALL_FIRST_PAYLOAD.as_bytes().to_vec()),
            (second.id, ALL_SECOND_PAYLOAD.as_bytes().to_vec()),
            (third.id, ALL_THIRD_PAYLOAD.as_bytes().to_vec()),
        ];
        let expected_ids = [first.id, second.id, third.id];
        let payloads = [ALL_FIRST_PAYLOAD, ALL_SECOND_PAYLOAD, ALL_THIRD_PAYLOAD];
        let mut harness = AdapterHarness::start_with_writer(
            ALL_FAIL_CASE,
            &suite,
            Timings::default(),
            Win32MonitorPort,
            FailingWriter::failing_all(),
        );

        harness.set_blocks(ALL_FAIL_CASE, &blocks);
        harness.await_wakes(ALL_FAIL_CASE, 1);
        let captured = harness.await_capture(ALL_FAIL_CASE);

        let write_started = Instant::now();
        if let Err(error) = harness.write(captured) {
            let elapsed = write_started.elapsed();
            let events = harness.events();
            panic!(
                "{ALL_FAIL_CASE}: write call failed after {:.3}s (deadline {:.3}s): {error}; harness: {}; events: [{}]",
                elapsed.as_secs_f64(),
                EVENT_DEADLINE.as_secs_f64(),
                harness.state_summary(),
                describe_events(&events, None),
            );
        }
        let outcome = harness.await_restore_outcome(ALL_FAIL_CASE);
        let restore_elapsed = write_started.elapsed();
        harness.await_wakes(ALL_FAIL_CASE, 2);
        let events = harness.events();
        let restore_context = format!(
            "after {:.3}s waiting for the restore outcome (deadline {:.3}s); harness: {}",
            restore_elapsed.as_secs_f64(),
            EVENT_DEADLINE.as_secs_f64(),
            harness.state_summary(),
        );
        if outcome != RestoreOutcome::Rejected {
            panic!(
                "{ALL_FAIL_CASE}: expected a Rejected restore outcome; {restore_context}; events: [{}]",
                describe_events(&events, None),
            );
        }
        assert_restore_write_failure_events(
            ALL_FAIL_CASE,
            &events,
            &expected_ids,
            &payloads,
            &restore_context,
        );
        harness.assert_quiet(ALL_FAIL_CASE, 2);

        let emptied = harness.fixture().snapshot(ALL_FAIL_CASE);
        assert_snapshot_blocks(ALL_FAIL_CASE, "after the all-failed restore", &emptied, &[]);

        let previous_sequence = emptied.sequence;
        harness.set_blocks(ALL_FAIL_CASE, &blocks);
        let new_sequence = harness.fixture().sequence();
        if new_sequence.is_none() || new_sequence == previous_sequence {
            let events = harness.events();
            panic!(
                "{ALL_FAIL_CASE}: expected a new Some clipboard sequence after setting the blocks again; previous sequence: {previous_sequence:?}, new sequence: {new_sequence:?}; harness: {}; events: [{}]",
                harness.state_summary(),
                describe_events(&events, None),
            );
        }
        harness.await_wakes(ALL_FAIL_CASE, 3);
        let recaptured = harness.await_capture(ALL_FAIL_CASE);
        harness.assert_quiet(ALL_FAIL_CASE, 3);
        let repeated = harness.fixture().snapshot(ALL_FAIL_CASE);
        assert_bundle_matches_snapshot(ALL_FAIL_CASE, &recaptured, &repeated);

        let drop_elapsed = harness.drop_adapter();
        let state = harness.state_summary();
        let events = harness.events();
        if drop_elapsed >= SHUTDOWN_DEADLINE {
            panic!(
                "{ALL_FAIL_CASE}: dropping the adapter took {:.3}s, exceeding the {:.3}s deadline; harness: {state}; events: [{}]",
                drop_elapsed.as_secs_f64(),
                SHUTDOWN_DEADLINE.as_secs_f64(),
                describe_events(&events, None),
            );
        }
        let shutdown_context = format!(
            "after shutdown in {:.3}s (deadline {:.3}s); harness: {state}",
            drop_elapsed.as_secs_f64(),
            SHUTDOWN_DEADLINE.as_secs_f64(),
        );
        assert_restore_write_failure_events(
            ALL_FAIL_CASE,
            &events,
            &expected_ids,
            &payloads,
            &shutdown_context,
        );
    }
}
