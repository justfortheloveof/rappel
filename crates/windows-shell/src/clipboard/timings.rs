//! Clipboard thread timings, replaceable in tests.
//!
//! Startup waiting and monitor recovery consume these values today; the read
//! retry and shutdown paths consume the remaining values.

use std::time::Duration;

/// Delays and limits used by the clipboard threads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[allow(dead_code)]
pub(crate) struct Timings {
    /// How long a thread may take to report its startup.
    pub(crate) start_timeout: Duration,
    /// First wait before creating a replacement monitor.
    pub(crate) monitor_initial_backoff: Duration,
    /// Cap on the wait between monitor creation attempts.
    pub(crate) monitor_max_backoff: Duration,
    /// Waits before re-reading a clipboard that could not be opened.
    pub(crate) read_retry_delays: [Duration; 3],
    /// Total time shutdown waits for the clipboard threads.
    pub(crate) shutdown_limit: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            start_timeout: Duration::from_secs(5),
            monitor_initial_backoff: Duration::from_millis(100),
            monitor_max_backoff: Duration::from_secs(30),
            read_retry_delays: [
                Duration::from_millis(250),
                Duration::from_millis(500),
                Duration::from_secs(1),
            ],
            shutdown_limit: Duration::from_secs(2),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_timings_are_the_production_values() {
        let timings = Timings::default();

        assert_eq!(timings.start_timeout, Duration::from_secs(5));
        assert_eq!(timings.monitor_initial_backoff, Duration::from_millis(100));
        assert_eq!(timings.monitor_max_backoff, Duration::from_secs(30));
        assert_eq!(
            timings.read_retry_delays,
            [
                Duration::from_millis(250),
                Duration::from_millis(500),
                Duration::from_secs(1),
            ]
        );
        assert_eq!(timings.shutdown_limit, Duration::from_secs(2));
    }
}
