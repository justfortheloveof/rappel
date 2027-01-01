//! Clipboard read contention: retry after release and logging on exhaustion.

use std::time::{Duration, Instant};

use super::super::timings::Timings;
use super::fixture;
use super::harness::{
    AdapterHarness, TriggerMonitorPort, assert_single_error_event, describe_events,
};
use super::{EVENT_DEADLINE, SHUTDOWN_DEADLINE, lock_suite};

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
