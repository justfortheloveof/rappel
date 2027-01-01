//! Startup, copy ordering, quiet periods and restart monitoring behavior.

use std::time::{Duration, Instant};

use rappel_core::SizeBudget;
use tracing::Level;

use super::super::platform::Win32MonitorPort;
use super::super::timings::Timings;
use super::fixture;
use super::harness::{
    AdapterHarness, BlockingWriter, RecordedEvent, RecoveringMonitorPort, ShellHarness,
};
use super::{
    CF_LOCALE, CF_OEMTEXT, CF_TEXT, CF_UNICODETEXT, EVENT_DEADLINE, SHUTDOWN_DEADLINE, lock_suite,
};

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

#[test]
fn monitor_loss_recovers_with_a_real_monitor_and_captures_after_recovery() {
    const CASE: &str = "monitor loss recovers with a real monitor and captures after recovery";
    const TEXT: &str = "Rappel capture after monitor recovery";
    const RECOVERED_MESSAGE: &str = "clipboard monitor lost";
    const MONITOR_THREAD: &str = "rappel-clipboard-monitor";

    let suite = lock_suite();
    let port = RecoveringMonitorPort::new();
    let recovering = port.handle();
    let timings = Timings {
        monitor_initial_backoff: Duration::from_millis(10),
        monitor_max_backoff: Duration::from_millis(50),
        ..Timings::default()
    };
    let mut harness = AdapterHarness::start(CASE, &suite, timings, port);

    let started = Instant::now();
    if !recovering.wait_until_recovered(EVENT_DEADLINE) {
        let elapsed = started.elapsed();
        let state = harness.state_summary();
        let recovery = recovering.summary();
        panic!(
            "{CASE}: timed out after {:.3}s waiting for monitor recovery (deadline {:.3}s); harness: {state}; recovering monitor: {recovery}",
            elapsed.as_secs_f64(),
            EVENT_DEADLINE.as_secs_f64(),
        );
    }
    harness.assert_quiet(CASE, 0);

    let snapshot = recovering.snapshot();
    let threads = &snapshot.create_threads;
    let same_thread = threads
        .first()
        .is_some_and(|(first, _)| threads.iter().all(|(thread, _)| thread == first));
    let named_monitor = threads
        .iter()
        .all(|(_, name)| name.as_deref() == Some(MONITOR_THREAD));
    if snapshot.create_count != 2
        || threads.len() != 2
        || !same_thread
        || !named_monitor
        || snapshot.injected_errors != 1
        || snapshot.normal_next_calls < 1
    {
        let state = harness.state_summary();
        let recovery = recovering.summary();
        panic!(
            "{CASE}: expected two monitor creations on one thread named {MONITOR_THREAD:?} after one injected error with normal monitor waits; creates: {}, create threads: {:?}, injected errors: {}, normal next calls: {}, stop calls: {}; harness: {state}; recovering monitor: {recovery}",
            snapshot.create_count,
            snapshot.create_threads,
            snapshot.injected_errors,
            snapshot.normal_next_calls,
            snapshot.stop_calls,
        );
    }

    harness.set_blocks(CASE, &stable_text_blocks(TEXT));
    harness.await_text_capture(CASE, TEXT, 1);

    let events = harness.events();
    let before_shutdown = format!(
        "before shutdown; harness: {}; recovering monitor: {}",
        harness.state_summary(),
        recovering.summary(),
    );
    assert_single_error_event(CASE, &events, RECOVERED_MESSAGE, TEXT, &before_shutdown);

    let elapsed = harness.drop_adapter();
    let state = harness.state_summary();
    if elapsed >= SHUTDOWN_DEADLINE {
        let recovery = recovering.summary();
        panic!(
            "{CASE}: dropping the adapter took {:.3}s, exceeding the {:.3}s deadline; harness: {state}; recovering monitor: {recovery}",
            elapsed.as_secs_f64(),
            SHUTDOWN_DEADLINE.as_secs_f64(),
        );
    }

    let events = harness.events();
    let after_shutdown = format!(
        "after shutdown; harness: {state}; recovering monitor: {}",
        recovering.summary(),
    );
    assert_single_error_event(CASE, &events, RECOVERED_MESSAGE, TEXT, &after_shutdown);

    let snapshot = recovering.snapshot();
    if snapshot.stop_calls != 1 {
        let recovery = recovering.summary();
        panic!(
            "{CASE}: expected exactly one monitor stop call after shutdown, got {}; harness: {state}; recovering monitor: {recovery}",
            snapshot.stop_calls,
        );
    }
}

#[test]
fn bounded_shutdown_with_real_ports_is_quiet_when_idle_and_reports_a_blocked_owner() {
    const CASE: &str = "bounded shutdown with real ports";
    const IDLE_CASE: &str = "bounded shutdown with real ports while idle";
    const BLOCKED_CASE: &str = "bounded shutdown with real ports while the owner write is blocked";
    const TEXT: &str = "Rappel payload held during blocked shutdown";
    const BLOCKED_MESSAGE: &str =
        "clipboard thread rappel-clipboard-owner did not stop before the shutdown limit";

    let suite = lock_suite();
    let shutdown_limit = Duration::from_millis(100);
    let timings = Timings {
        shutdown_limit,
        ..Timings::default()
    };
    let shutdown_margin = shutdown_limit + Duration::from_secs(1);

    {
        let mut harness = AdapterHarness::start(IDLE_CASE, &suite, timings, Win32MonitorPort);
        let elapsed = harness.drop_adapter();
        let events = harness.events();
        if !events.is_empty() || elapsed >= shutdown_margin {
            let state = harness.state_summary();
            panic!(
                "{IDLE_CASE}: expected shutdown within {:.3}s with no recorded events, took {:.3}s (limit {:.3}s); harness: {state}; events: [{}]",
                shutdown_margin.as_secs_f64(),
                elapsed.as_secs_f64(),
                shutdown_limit.as_secs_f64(),
                describe_events(&events, None),
            );
        }
    }

    let (writer, control) = BlockingWriter::new();
    let mut harness =
        AdapterHarness::start_with_writer(CASE, &suite, timings, Win32MonitorPort, writer);
    let _gate_release_guard = control.clone();

    harness.set_blocks(CASE, &stable_text_blocks(TEXT));
    let content = harness.await_text_capture(CASE, TEXT, 1);
    if let Err(error) = harness.write(content) {
        let state = harness.state_summary();
        let control_summary = control.summary();
        panic!(
            "{CASE}: could not queue a write; {error}; harness: {state}; blocking writer: {control_summary}",
        );
    }

    let started = Instant::now();
    if !control.wait_until_blocked(EVENT_DEADLINE) {
        let elapsed = started.elapsed();
        let state = harness.state_summary();
        let control_summary = control.summary();
        panic!(
            "{BLOCKED_CASE}: timed out after {:.3}s waiting for the owner write to block (deadline {:.3}s); harness: {state}; blocking writer: {control_summary}",
            elapsed.as_secs_f64(),
            EVENT_DEADLINE.as_secs_f64(),
        );
    }

    let elapsed = harness.drop_adapter();
    control.release();
    let started = Instant::now();
    let finished = control.wait_until_finished(EVENT_DEADLINE);
    if !finished {
        let finish_elapsed = started.elapsed();
        let state = harness.state_summary();
        let control_summary = control.summary();
        panic!(
            "{BLOCKED_CASE}: timed out after {:.3}s waiting for the blocked writer to finish after release (deadline {:.3}s); harness: {state}; blocking writer: {control_summary}",
            finish_elapsed.as_secs_f64(),
            EVENT_DEADLINE.as_secs_f64(),
        );
    }

    if elapsed < shutdown_limit || elapsed >= shutdown_margin {
        let state = harness.state_summary();
        let control_summary = control.summary();
        panic!(
            "{BLOCKED_CASE}: expected adapter shutdown to wait at least the {:.3}s shutdown limit and return within {:.3}s, took {:.3}s; harness: {state}; blocking writer: {control_summary}",
            shutdown_limit.as_secs_f64(),
            shutdown_margin.as_secs_f64(),
            elapsed.as_secs_f64(),
        );
    }

    let events = harness.events();
    let context = format!(
        "after blocked shutdown; harness: {}; blocking writer: {}",
        harness.state_summary(),
        control.summary(),
    );
    assert_single_error_event(BLOCKED_CASE, &events, BLOCKED_MESSAGE, TEXT, &context);
}

fn assert_single_error_event(
    case: &str,
    events: &[RecordedEvent],
    expected_message: &str,
    payload: &str,
    context: &str,
) {
    let content_leaked = events.iter().any(|event| {
        event.message.contains(payload)
            || event
                .fields
                .iter()
                .any(|(name, value)| name.contains(payload) || value.contains(payload))
    });
    if events.len() != 1
        || events[0].level != Level::ERROR
        || events[0].message != expected_message
        || !events[0].fields.is_empty()
        || content_leaked
    {
        panic!(
            "{case}: expected exactly one content-free ERROR event with message {expected_message:?}; {context}; events: [{}]",
            describe_events(events, Some(expected_message)),
        );
    }
}

fn describe_events(events: &[RecordedEvent], expected_message: Option<&str>) -> String {
    events
        .iter()
        .map(|event| describe_event(event, expected_message))
        .collect::<Vec<_>>()
        .join("; ")
}

fn describe_event(event: &RecordedEvent, expected_message: Option<&str>) -> String {
    let message = match expected_message {
        Some(expected) if event.message == expected => format!("message={expected:?}"),
        _ => format!(
            "message=unexpected message ({} chars)",
            event.message.chars().count()
        ),
    };
    let fields = event
        .fields
        .iter()
        .map(|(name, value)| format!("{name}={} chars", value.chars().count()))
        .collect::<Vec<_>>()
        .join(", ");
    format!("level={:?} {message} fields=[{fields}]", event.level)
}

fn stable_text_blocks(text: &str) -> Vec<(u32, Vec<u8>)> {
    let mut legacy = text.as_bytes().to_vec();
    legacy.push(0);
    vec![
        (CF_UNICODETEXT, fixture::utf16_text_block(text)),
        (CF_TEXT, legacy.clone()),
        (CF_OEMTEXT, legacy),
        (CF_LOCALE, fixture::cf_locale_block(0x0409)),
    ]
}
