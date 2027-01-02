//! Deadline- and ceiling-bounded read for one Linux clipboard capture.
//!
//! The module owns the total read deadline, the payload ceiling, the stoppable
//! poll/read loop and overflow rejection. It deals only in byte sources; no
//! Wayland types cross this boundary.

use std::io::{self, Read};
use std::os::fd::{AsFd, AsRawFd, RawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rappel_core::READ_CEILING;

/// The one total deadline for reading a clipboard offer.
pub(crate) const READ_TIMEOUT: Duration = Duration::from_secs(2);
const READ_CEILING_BYTES: usize = READ_CEILING as usize;
const READ_CHUNK_BYTES: usize = 64 * 1024;
pub(crate) const STOP_POLL_SLICE: Duration = Duration::from_millis(25);

/// Result of waiting one short slice for readable bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Readiness {
    Ready,
    TimedOut,
    Interrupted,
}

/// A byte source that can wait for readability and be polled without blocking.
pub(crate) trait ReadSource {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize>;
    fn wait_readable(&mut self, slice: Duration) -> io::Result<Readiness>;
}

impl<T: Read + AsFd> ReadSource for T {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        Read::read(self, buffer)
    }

    fn wait_readable(&mut self, slice: Duration) -> io::Result<Readiness> {
        poll_descriptor(self.as_fd().as_raw_fd(), slice)
    }
}

/// Reads one offered payload under a single total deadline and an inclusive
/// ceiling. Returns `None` for timeout, stop, read/poll failure or overflow.
pub(crate) fn read_bounded(reader: &mut impl ReadSource, stopping: &AtomicBool) -> Option<Vec<u8>> {
    read_bounded_with_limits(reader, READ_CEILING_BYTES, READ_TIMEOUT, stopping)
}

fn read_bounded_with_limits(
    reader: &mut impl ReadSource,
    ceiling: usize,
    timeout: Duration,
    stopping: &AtomicBool,
) -> Option<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut payload = Payload::new(ceiling);

    loop {
        check_running(deadline, stopping)?;
        wait_until_readable(reader, deadline, stopping)?;

        let result = if payload.is_full() {
            let mut probe = [0u8; 1];
            match reader.read(&mut probe) {
                Ok(0) => return Some(payload.finish()),
                Ok(_) => return None,
                Err(error) => Err(error),
            }
        } else {
            payload.read_from(reader)
        };

        match result {
            Ok(0) => return Some(payload.finish()),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
            Err(_) => return None,
        }
    }
}

fn check_running(deadline: Instant, stopping: &AtomicBool) -> Option<()> {
    if stopping.load(Ordering::Acquire) {
        return None;
    }
    if Instant::now() >= deadline {
        return None;
    }
    Some(())
}

fn wait_until_readable(
    reader: &mut impl ReadSource,
    deadline: Instant,
    stopping: &AtomicBool,
) -> Option<()> {
    loop {
        check_running(deadline, stopping)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let slice = remaining.min(STOP_POLL_SLICE);
        match reader.wait_readable(slice) {
            Ok(Readiness::Ready) => {
                check_running(deadline, stopping)?;
                return Some(());
            }
            Ok(Readiness::TimedOut | Readiness::Interrupted) => {}
            Err(_) => return None,
        }
    }
}

/// Accumulates one payload up to its ceiling while keeping every read buffer
/// initialized and every allocation at or below the ceiling.
struct Payload {
    bytes: Vec<u8>,
    filled: usize,
    ceiling: usize,
}

impl Payload {
    fn new(ceiling: usize) -> Self {
        Self {
            bytes: Vec::new(),
            filled: 0,
            ceiling,
        }
    }

    fn is_full(&self) -> bool {
        self.filled == self.ceiling
    }

    fn read_from(&mut self, reader: &mut impl ReadSource) -> io::Result<usize> {
        self.grow_for_next_read();
        let end = self
            .bytes
            .len()
            .min(self.filled.saturating_add(READ_CHUNK_BYTES))
            .min(self.ceiling);
        let count = reader.read(&mut self.bytes[self.filled..end])?;
        self.filled += count;
        Ok(count)
    }

    /// Grows the initialized window geometrically with `reserve_exact`, never
    /// past the ceiling, so automatic Vec doubling cannot overallocate.
    fn grow_for_next_read(&mut self) {
        if self.filled < self.bytes.len() {
            return;
        }
        let target = self
            .filled
            .saturating_add(self.filled.max(READ_CHUNK_BYTES))
            .min(self.ceiling);
        if target > self.bytes.len() {
            self.bytes.reserve_exact(target - self.bytes.len());
            self.bytes.resize(target, 0);
        }
    }

    fn finish(mut self) -> Vec<u8> {
        self.bytes.truncate(self.filled);
        self.bytes
    }
}

fn poll_descriptor(fd: RawFd, timeout: Duration) -> io::Result<Readiness> {
    let mut descriptor = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut descriptor, 1, poll_timeout_ms(timeout)) };
    if ready > 0 {
        if descriptor.revents & libc::POLLNVAL != 0 {
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        }
        return Ok(Readiness::Ready);
    }
    if ready == 0 {
        return Ok(Readiness::TimedOut);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::Interrupted {
        return Ok(Readiness::Interrupted);
    }
    Err(error)
}

pub(crate) fn poll_timeout_ms(timeout: Duration) -> libc::c_int {
    let millis = timeout.as_micros().div_ceil(1000).max(1);
    millis.min(libc::c_int::MAX as u128) as libc::c_int
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use rappel_core::READ_CEILING;

    use super::{
        READ_CEILING_BYTES, ReadSource, Readiness, read_bounded, read_bounded_with_limits,
    };

    struct BytesSource {
        data: Vec<u8>,
        position: usize,
        chunk: usize,
        error_at: Option<usize>,
        fail_wait: bool,
        interrupts_left: usize,
        read_calls: usize,
        wait_calls: usize,
    }

    impl BytesSource {
        fn new(data: Vec<u8>) -> Self {
            Self {
                data,
                position: 0,
                chunk: usize::MAX,
                error_at: None,
                fail_wait: false,
                interrupts_left: 0,
                read_calls: 0,
                wait_calls: 0,
            }
        }

        fn chunked(data: Vec<u8>, chunk: usize) -> Self {
            Self {
                chunk,
                ..Self::new(data)
            }
        }

        fn failing_after(mut self, error_at: usize) -> Self {
            self.error_at = Some(error_at);
            self
        }

        fn failing_wait(mut self) -> Self {
            self.fail_wait = true;
            self
        }

        fn interrupting_once(mut self) -> Self {
            self.interrupts_left = 1;
            self
        }
    }

    impl ReadSource for BytesSource {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.read_calls += 1;
            let available = match self.error_at {
                Some(error_at) => {
                    if self.position >= error_at {
                        return Err(io::Error::other("read failed"));
                    }
                    error_at - self.position
                }
                None => self.data.len() - self.position,
            };
            let remaining = &self.data[self.position..];
            let count = buffer
                .len()
                .min(self.chunk)
                .min(remaining.len())
                .min(available);
            buffer[..count].copy_from_slice(&remaining[..count]);
            self.position += count;
            Ok(count)
        }

        fn wait_readable(&mut self, _slice: Duration) -> io::Result<Readiness> {
            self.wait_calls += 1;
            if self.fail_wait {
                return Err(io::Error::other("poll failed"));
            }
            if self.interrupts_left > 0 {
                self.interrupts_left -= 1;
                return Ok(Readiness::Interrupted);
            }
            Ok(Readiness::Ready)
        }
    }

    struct StalledSource {
        read_calls: usize,
        wait_calls: usize,
    }

    impl StalledSource {
        fn new() -> Self {
            Self {
                read_calls: 0,
                wait_calls: 0,
            }
        }
    }

    impl ReadSource for StalledSource {
        fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
            self.read_calls += 1;
            Ok(0)
        }

        fn wait_readable(&mut self, slice: Duration) -> io::Result<Readiness> {
            self.wait_calls += 1;
            thread::sleep(slice);
            Ok(Readiness::TimedOut)
        }
    }

    struct TrickleSource {
        available: usize,
        position: usize,
        delay: Duration,
    }

    impl ReadSource for TrickleSource {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.position >= self.available || buffer.is_empty() {
                return Ok(0);
            }
            buffer[0] = b'a';
            self.position += 1;
            Ok(1)
        }

        fn wait_readable(&mut self, slice: Duration) -> io::Result<Readiness> {
            thread::sleep(slice.min(self.delay));
            Ok(Readiness::Ready)
        }
    }

    /// Generates bytes on demand so production-ceiling tests do not need a
    /// second full-size allocation for the input.
    struct FillingSource {
        remaining: usize,
    }

    impl ReadSource for FillingSource {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = buffer.len().min(self.remaining);
            buffer[..count].fill(b'a');
            self.remaining -= count;
            Ok(count)
        }

        fn wait_readable(&mut self, _slice: Duration) -> io::Result<Readiness> {
            Ok(Readiness::Ready)
        }
    }

    fn read_with_ceiling(source: &mut impl ReadSource, ceiling: usize) -> Option<Vec<u8>> {
        let stopping = AtomicBool::new(false);
        read_bounded_with_limits(source, ceiling, Duration::from_millis(50), &stopping)
    }

    #[test]
    fn an_empty_reader_yields_an_empty_payload() {
        let mut source = BytesSource::new(Vec::new());

        assert_eq!(read_with_ceiling(&mut source, 8), Some(Vec::new()));
    }

    #[test]
    fn an_exact_ceiling_payload_is_accepted_within_the_ceiling() {
        let mut source = BytesSource::chunked(b"abcdefgh".to_vec(), 3);

        let payload =
            read_with_ceiling(&mut source, 8).expect("the exact-ceiling payload must be accepted");

        assert_eq!(payload, b"abcdefgh");
        assert!(payload.capacity() <= 8);
        assert_eq!(source.position, 8);
    }

    #[test]
    fn a_ceiling_plus_one_payload_is_rejected_whole() {
        let mut source = BytesSource::new(b"abcdefghi".to_vec());

        assert_eq!(read_with_ceiling(&mut source, 8), None);
        assert_eq!(source.position, 9);
    }

    #[test]
    fn a_far_above_ceiling_payload_is_rejected_after_one_extra_byte() {
        let mut source = BytesSource::new(vec![b'a'; 10_000]);

        assert_eq!(read_with_ceiling(&mut source, 8), None);
        assert_eq!(source.position, 9);
    }

    #[test]
    fn chunked_payloads_are_accepted_at_the_ceiling_and_rejected_above_it() {
        let mut accepted = BytesSource::chunked(b"abcdefgh".to_vec(), 2);
        let payload = read_with_ceiling(&mut accepted, 8).expect("chunked exact ceiling");
        assert_eq!(payload, b"abcdefgh");
        assert!(payload.capacity() <= 8);

        let mut rejected = BytesSource::chunked(b"abcdefghi".to_vec(), 2);
        assert_eq!(read_with_ceiling(&mut rejected, 8), None);
        assert_eq!(rejected.position, 9);
        assert!(rejected.read_calls > 4);
    }

    #[test]
    fn a_short_payload_ends_at_eof() {
        let mut source = BytesSource::chunked(b"abc".to_vec(), 2);

        assert_eq!(read_with_ceiling(&mut source, 8), Some(b"abc".to_vec()));
    }

    #[test]
    fn read_errors_drop_the_capture() {
        let mut source = BytesSource::new(vec![b'a'; 16]).failing_after(3);

        assert_eq!(read_with_ceiling(&mut source, 8), None);
        assert_eq!(source.position, 3);
    }

    #[test]
    fn poll_errors_drop_the_capture_without_reading() {
        let mut source = BytesSource::new(b"abc".to_vec()).failing_wait();

        assert_eq!(read_with_ceiling(&mut source, 8), None);
        assert_eq!(source.read_calls, 0);
    }

    #[test]
    fn interrupted_waits_are_retried() {
        let mut source = BytesSource::new(b"abc".to_vec()).interrupting_once();

        assert_eq!(read_with_ceiling(&mut source, 8), Some(b"abc".to_vec()));
        assert_eq!(source.wait_calls, 3);
    }

    #[test]
    fn a_stalled_reader_times_out() {
        let mut source = StalledSource::new();
        let stopping = AtomicBool::new(false);
        let started = Instant::now();

        let payload =
            read_bounded_with_limits(&mut source, 8, Duration::from_millis(60), &stopping);

        let elapsed = started.elapsed();
        assert_eq!(payload, None);
        assert!(elapsed >= Duration::from_millis(50), "{elapsed:?}");
        assert!(elapsed < Duration::from_millis(500), "{elapsed:?}");
        assert_eq!(source.read_calls, 0);
        assert!(source.wait_calls >= 2);
    }

    #[test]
    fn trickled_data_is_bounded_by_one_total_deadline() {
        let mut source = TrickleSource {
            available: 100,
            position: 0,
            delay: Duration::from_millis(10),
        };
        let stopping = AtomicBool::new(false);
        let started = Instant::now();

        let payload =
            read_bounded_with_limits(&mut source, 64, Duration::from_millis(60), &stopping);

        let elapsed = started.elapsed();
        assert_eq!(payload, None, "a trickle must not extend the one deadline");
        assert!(elapsed >= Duration::from_millis(50), "{elapsed:?}");
        assert!(elapsed < Duration::from_millis(400), "{elapsed:?}");
        assert!(
            source.position < 100,
            "the stream must stop at the deadline"
        );
    }

    #[test]
    fn stopping_interrupts_a_stalled_wait_promptly() {
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopping);
        let started = Instant::now();
        let handle = thread::spawn(move || {
            let mut source = StalledSource::new();
            let payload =
                read_bounded_with_limits(&mut source, 8, Duration::from_secs(5), &stopping);
            (payload, source.read_calls)
        });

        thread::sleep(Duration::from_millis(30));
        stop.store(true, Ordering::Release);
        let (payload, read_calls) = handle.join().expect("reader thread");

        assert_eq!(payload, None);
        assert_eq!(read_calls, 0);
        assert!(
            started.elapsed() < Duration::from_millis(400),
            "shutdown must not wait out the deadline: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn an_already_stopped_read_returns_without_reading_or_waiting() {
        let mut source = StalledSource::new();
        let stopping = AtomicBool::new(true);
        let started = Instant::now();

        let payload = read_bounded_with_limits(&mut source, 8, Duration::from_secs(5), &stopping);

        assert_eq!(payload, None);
        assert!(started.elapsed() < Duration::from_millis(100));
        assert_eq!(source.read_calls, 0);
        assert_eq!(source.wait_calls, 0);
    }

    #[test]
    fn the_production_ceiling_accepts_exactly_and_rejects_one_more_byte() {
        let stopping = AtomicBool::new(false);
        let ceiling = READ_CEILING as usize;
        let mut exact = FillingSource { remaining: ceiling };

        let timeout = Duration::from_secs(60);
        let payload = read_bounded_with_limits(&mut exact, READ_CEILING_BYTES, timeout, &stopping)
            .expect("a payload exactly at the shared ceiling must be accepted");
        assert_eq!(payload.len(), ceiling);
        assert!(payload.capacity() <= ceiling);
        assert_eq!(exact.remaining, 0);
        drop(payload);

        let mut above = FillingSource {
            remaining: ceiling + 1,
        };
        assert_eq!(
            read_bounded_with_limits(&mut above, READ_CEILING_BYTES, timeout, &stopping),
            None
        );
        assert_eq!(above.remaining, 0);
    }

    #[test]
    fn a_pipe_reads_through_the_libc_poll_loop() {
        let (mut reader, mut writer) = UnixStream::pair().expect("socket pair");
        let writer_thread = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            writer.write_all(b"hello").expect("write payload");
        });
        let stopping = AtomicBool::new(false);

        let payload = read_bounded(&mut reader, &stopping);
        writer_thread.join().expect("writer thread");

        assert_eq!(payload, Some(b"hello".to_vec()));
    }

    #[test]
    fn a_stalled_pipe_times_out_through_the_libc_poll_loop() {
        let (_writer, mut reader) = UnixStream::pair().expect("socket pair");
        let stopping = AtomicBool::new(false);
        let started = Instant::now();

        let payload =
            read_bounded_with_limits(&mut reader, 8, Duration::from_millis(60), &stopping);

        let elapsed = started.elapsed();
        assert_eq!(payload, None);
        assert!(elapsed >= Duration::from_millis(50), "{elapsed:?}");
        assert!(elapsed < Duration::from_millis(500), "{elapsed:?}");
    }

    #[test]
    fn shutdown_interrupts_a_stalled_pipe_wait_promptly() {
        let (_writer, mut reader) = UnixStream::pair().expect("socket pair");
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopping);
        let started = Instant::now();
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            stop.store(true, Ordering::Release);
        });

        let payload = read_bounded(&mut reader, &stopping);
        handle.join().expect("stopper thread");

        assert_eq!(payload, None);
        assert!(
            started.elapsed() < Duration::from_millis(400),
            "shutdown must not wait out the deadline: {:?}",
            started.elapsed()
        );
    }
}
