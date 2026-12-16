//! Bounded Hyprland IPC transport and visibility orchestration.
//!
//! Every operation — hide, summon or the active-window query — starts with
//! one overall deadline that bounds its connect, write and read legs. Each
//! request still opens one fresh Unix-domain connection to the captured
//! command socket, and replies are read in chunks under a byte ceiling so a
//! stalled or over-productive compositor cannot block a caller or allocate
//! without bound.

use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::ShellError;
use crate::ipc;

const PRODUCTION_DEADLINE: Duration = Duration::from_secs(1);
const PRODUCTION_MAX_REPLY_BYTES: usize = 16 * 1024 * 1024;
const READ_CHUNK_BYTES: usize = 8 * 1024;
const CONNECT_RETRY_SLICE: Duration = Duration::from_millis(5);
const STOP_POLL_SLICE: Duration = Duration::from_millis(25);

/// The fixed bounds an IPC operation runs under. Production values are fixed;
/// tests can inject shorter deadlines and smaller ceilings through the shell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct IpcLimits {
    deadline: Duration,
    max_reply_bytes: usize,
}

impl IpcLimits {
    pub(crate) const fn production() -> Self {
        Self {
            deadline: PRODUCTION_DEADLINE,
            max_reply_bytes: PRODUCTION_MAX_REPLY_BYTES,
        }
    }

    #[cfg(test)]
    pub(crate) const fn for_tests(deadline: Duration, max_reply_bytes: usize) -> Self {
        Self {
            deadline,
            max_reply_bytes,
        }
    }
}

/// Hides this process's window into the dedicated special workspace: query
/// the monitors, then — only while the special workspace is open — the
/// clients, then dispatch and judge. A closed special workspace (or a
/// monitors reply that cannot be judged, the fail-safe that reports it
/// closed) takes the plain move, the unchanged normal path. An open one
/// leaves the decision to the window's own workspace, from the clients
/// reply: a window sitting on the special workspace is hidden by the toggle
/// dispatch, which also returns focus to the previous workspace; a window
/// elsewhere is already out of the user's view, and a clients reply that
/// cannot place the window — malformed, or carrying no client for the pid —
/// reports no verdict, so those cases dispatch nothing at all: moving
/// onto an open special workspace would expose the window to the user
/// standing there. Both query legs fail quietly, each to its own safe answer
/// (closed, or no dispatch); the dispatch reply is judged like a summon
/// move: anything but `ok` is an error the caller logs.
// Retained as the direct runtime entry point; the worker uses the stop-aware path.
#[allow(dead_code)]
pub(crate) fn hide(socket_path: &Path, pid: u32, limits: IpcLimits) -> Result<(), ShellError> {
    hide_operation(socket_path, pid, limits, None)
}

fn hide_until_stopped(
    socket_path: &Path,
    pid: u32,
    limits: IpcLimits,
    stopping: &AtomicBool,
) -> Result<(), ShellError> {
    hide_operation(socket_path, pid, limits, Some(stopping))
}

fn hide_operation(
    socket_path: &Path,
    pid: u32,
    limits: IpcLimits,
    stopping: Option<&AtomicBool>,
) -> Result<(), ShellError> {
    let operation = Operation::start(limits, stopping);
    let monitors = operation.request(socket_path, &ipc::monitors_query());
    let special_open = monitors.is_ok_and(|reply| ipc::is_special_workspace_open(&reply));
    if special_open {
        let clients = operation.request(socket_path, &ipc::clients_query());
        let on_special = clients
            .ok()
            .and_then(|reply| ipc::app_window_workspace_is_special(&reply, pid));
        if on_special != Some(true) {
            // The window sits elsewhere, or the clients reply cannot place
            // it: dispatch nothing — never a move onto an open special
            // workspace, never a blind toggle.
            return Ok(());
        }
        let reply = operation.request(socket_path, &ipc::toggle_special_command())?;
        return ipc::judge_move_reply(&reply);
    }
    let reply = operation.request(socket_path, &ipc::hide_command(pid))?;
    ipc::judge_move_reply(&reply)
}

/// Moves this process's window back onto the active workspace: query the
/// active workspace id, then one move dispatch — move + workspace change +
/// focus + cursor warp in one command, following the no-focus-only rule
/// documented on [`ipc::summon_move_command`]. Both replies are judged:
/// anything but a well-formed id or `ok` is an error the caller logs.
///
/// Animation suppression (`no_anim`, `alter_zorder top`) is deliberately
/// not sent; add them only if live use shows animation artifacts on restore.
#[allow(dead_code)]
pub(crate) fn summon(socket_path: &Path, pid: u32, limits: IpcLimits) -> Result<(), ShellError> {
    summon_operation(socket_path, pid, limits, None)
}

fn summon_until_stopped(
    socket_path: &Path,
    pid: u32,
    limits: IpcLimits,
    stopping: &AtomicBool,
) -> Result<(), ShellError> {
    summon_operation(socket_path, pid, limits, Some(stopping))
}

fn summon_operation(
    socket_path: &Path,
    pid: u32,
    limits: IpcLimits,
    stopping: Option<&AtomicBool>,
) -> Result<(), ShellError> {
    let operation = Operation::start(limits, stopping);
    let reply = operation.request(socket_path, &ipc::active_workspace_query())?;
    let workspace_id = ipc::parse_active_workspace_id(&reply)?;
    let reply = operation.request(socket_path, &ipc::summon_move_command(workspace_id, pid))?;
    ipc::judge_move_reply(&reply)
}

/// Judges whether this process's window is the compositor's active window:
/// one query for the active window, its `pid` parsed out and compared with
/// the window identity the moves select with — this process's pid. The reply
/// is judged like the others: a connect failure or a malformed reply is an
/// error the caller judges, never a guess.
pub(crate) fn active_window_is_app(
    socket_path: &Path,
    pid: u32,
    limits: IpcLimits,
) -> Result<bool, ShellError> {
    let operation = Operation::start(limits, None);
    let reply = operation.request(socket_path, &ipc::active_window_query())?;
    let active_pid = ipc::parse_active_window_pid(&reply)?;
    Ok(active_pid == pid)
}

/// One visibility transition submitted to the worker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VisibilityStep {
    Hide,
    Summon,
}

impl VisibilityStep {
    fn execute(self, socket_path: &Path, pid: u32, limits: IpcLimits, stopping: &AtomicBool) {
        let result = match self {
            Self::Hide => hide_until_stopped(socket_path, pid, limits, stopping),
            Self::Summon => summon_until_stopped(socket_path, pid, limits, stopping),
        };
        if stopping.load(Ordering::Acquire) {
            return;
        }
        if let Err(error) = result {
            match self {
                Self::Hide => tracing::error!("window hide failed: {error}"),
                Self::Summon => tracing::error!("window summon failed: {error}"),
            }
        }
    }
}

/// Runs hide and summon steps on one long-lived thread. Only the latest
/// not-yet-started step is kept: a newer submission replaces a pending one,
/// while the in-flight step always runs to completion first.
pub(crate) struct VisibilityWorker {
    state: Arc<WorkerState>,
    handle: Option<JoinHandle<()>>,
}

struct WorkerState {
    pending: Mutex<Option<VisibilityStep>>,
    submitted: Condvar,
    stopping: AtomicBool,
}

impl VisibilityWorker {
    pub(crate) fn start(socket_path: PathBuf, pid: u32, limits: IpcLimits) -> io::Result<Self> {
        let state = Arc::new(WorkerState {
            pending: Mutex::new(None),
            submitted: Condvar::new(),
            stopping: AtomicBool::new(false),
        });
        let worker_state = Arc::clone(&state);
        let handle = thread::Builder::new()
            .name("rappel-visibility".to_owned())
            .spawn(move || run_visibility_worker(&worker_state, &socket_path, pid, limits))?;
        Ok(Self {
            state,
            handle: Some(handle),
        })
    }

    pub(crate) fn submit(&self, step: VisibilityStep) {
        if self.is_stopping() {
            return;
        }
        let mut pending = lock_pending(&self.state);
        if self.is_stopping() {
            return;
        }
        *pending = Some(step);
        self.state.submitted.notify_one();
    }

    pub(crate) fn shutdown(&mut self) {
        self.state.stopping.store(true, Ordering::Release);
        *lock_pending(&self.state) = None;
        self.state.submitted.notify_all();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }

    fn is_stopping(&self) -> bool {
        self.state.stopping.load(Ordering::Acquire)
    }
}

impl Drop for VisibilityWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn lock_pending(state: &WorkerState) -> MutexGuard<'_, Option<VisibilityStep>> {
    state
        .pending
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn run_visibility_worker(state: &WorkerState, socket_path: &Path, pid: u32, limits: IpcLimits) {
    loop {
        let step = {
            let mut pending = lock_pending(state);
            loop {
                if state.stopping.load(Ordering::Acquire) {
                    *pending = None;
                    return;
                }
                if let Some(step) = pending.take() {
                    break step;
                }
                pending = state
                    .submitted
                    .wait(pending)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        if state.stopping.load(Ordering::Acquire) {
            return;
        }
        step.execute(socket_path, pid, limits, &state.stopping);
    }
}

struct Operation<'a> {
    deadline: Instant,
    max_reply_bytes: usize,
    stopping: Option<&'a AtomicBool>,
}

impl<'a> Operation<'a> {
    fn start(limits: IpcLimits, stopping: Option<&'a AtomicBool>) -> Self {
        Self {
            deadline: Instant::now() + limits.deadline,
            max_reply_bytes: limits.max_reply_bytes,
            stopping,
        }
    }

    fn request(&self, socket_path: &Path, command: &str) -> Result<String, ShellError> {
        ensure_running(self.stopping)?;
        send_request(
            socket_path,
            command,
            self.deadline,
            self.max_reply_bytes,
            self.stopping,
        )
    }
}

fn ensure_running(stopping: Option<&AtomicBool>) -> Result<(), ShellError> {
    if stopping.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(ShellError::Ipc("operation cancelled".to_owned()));
    }
    Ok(())
}

fn send_request(
    socket_path: &Path,
    command: &str,
    deadline: Instant,
    max_reply_bytes: usize,
    stopping: Option<&AtomicBool>,
) -> Result<String, ShellError> {
    let mut stream = connect_bounded(socket_path, deadline, stopping)?;
    write_all_bounded(&mut stream, command.as_bytes(), deadline, stopping)?;
    read_reply_bounded(&mut stream, deadline, max_reply_bytes, stopping)
}

fn connect_bounded(
    socket_path: &Path,
    deadline: Instant,
    stopping: Option<&AtomicBool>,
) -> Result<UnixStream, ShellError> {
    ensure_running(stopping)?;
    let (address, address_len) = unix_socket_address(socket_path)?;
    remaining_until(deadline, "connect")?;

    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        let error = io::Error::last_os_error();
        return Err(ShellError::Ipc(format!("connect failed: {error}")));
    }
    // The descriptor was just created and is owned solely by this stream.
    let stream = unsafe { UnixStream::from_raw_fd(fd) };

    loop {
        ensure_running(stopping)?;
        let result = unsafe {
            libc::connect(
                stream.as_raw_fd(),
                (&address as *const libc::sockaddr_un).cast::<libc::sockaddr>(),
                address_len,
            )
        };
        if result == 0 {
            ensure_running(stopping)?;
            return Ok(stream);
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(code) if code == libc::EISCONN => {
                ensure_running(stopping)?;
                return Ok(stream);
            }
            Some(code) if code == libc::EINPROGRESS || code == libc::EALREADY => {
                wait_until_ready(
                    stream.as_raw_fd(),
                    libc::POLLOUT,
                    deadline,
                    "connect",
                    stopping,
                )?;
                ensure_running(stopping)?;
                check_socket_error(&stream)?;
                return Ok(stream);
            }
            Some(code) if code == libc::EAGAIN || code == libc::EINTR => {
                // A nonblocking Unix-domain connect reports a full listener
                // backlog as EAGAIN without entering the connecting state, so
                // wait briefly and retry until the operation deadline instead
                // of polling a socket that is still unconnected.
                ensure_running(stopping)?;
                let remaining = remaining_until(deadline, "connect")?;
                std::thread::sleep(remaining.min(CONNECT_RETRY_SLICE));
            }
            _ => return Err(ShellError::Ipc(format!("connect failed: {error}"))),
        }
    }
}

fn unix_socket_address(
    socket_path: &Path,
) -> Result<(libc::sockaddr_un, libc::socklen_t), ShellError> {
    let bytes = socket_path.as_os_str().as_bytes();
    if bytes.contains(&0) {
        return Err(ShellError::Ipc(
            "connect failed: socket path contains a NUL byte".to_owned(),
        ));
    }
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.len() >= address.sun_path.len() {
        return Err(ShellError::Ipc(
            "connect failed: socket path is too long".to_owned(),
        ));
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    // The length check above leaves the trailing NUL in the zeroed array.
    unsafe {
        std::ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            address.sun_path.as_mut_ptr().cast::<u8>(),
            bytes.len(),
        );
    }
    let path_offset = std::mem::offset_of!(libc::sockaddr_un, sun_path);
    let address_len = path_offset + bytes.len() + 1;
    Ok((address, address_len as libc::socklen_t))
}

fn check_socket_error(stream: &UnixStream) -> Result<(), ShellError> {
    let mut socket_error: libc::c_int = 0;
    let mut length = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_ERROR,
            (&mut socket_error as *mut libc::c_int).cast::<libc::c_void>(),
            &mut length,
        )
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        return Err(ShellError::Ipc(format!("connect failed: {error}")));
    }
    if socket_error != 0 {
        let error = io::Error::from_raw_os_error(socket_error);
        return Err(ShellError::Ipc(format!("connect failed: {error}")));
    }
    Ok(())
}

fn write_all_bounded(
    stream: &mut UnixStream,
    command: &[u8],
    deadline: Instant,
    stopping: Option<&AtomicBool>,
) -> Result<(), ShellError> {
    let mut written = 0;
    while written < command.len() {
        ensure_running(stopping)?;
        remaining_until(deadline, "write")?;
        match stream.write(&command[written..]) {
            Ok(0) => {
                return Err(ShellError::Ipc(
                    "write failed: failed to write whole buffer".to_owned(),
                ));
            }
            Ok(count) => written += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                wait_until_ready(
                    stream.as_raw_fd(),
                    libc::POLLOUT,
                    deadline,
                    "write",
                    stopping,
                )?;
            }
            Err(error) => {
                return Err(ShellError::Ipc(format!("write failed: {error}")));
            }
        }
    }
    Ok(())
}

fn read_reply_bounded(
    stream: &mut UnixStream,
    deadline: Instant,
    max_reply_bytes: usize,
    stopping: Option<&AtomicBool>,
) -> Result<String, ShellError> {
    let mut reply = Vec::new();
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    loop {
        ensure_running(stopping)?;
        remaining_until(deadline, "read")?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => append_reply_chunk(&mut reply, &chunk[..count], max_reply_bytes)?,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                wait_until_ready(stream.as_raw_fd(), libc::POLLIN, deadline, "read", stopping)?;
            }
            Err(error) => {
                return Err(ShellError::Ipc(format!("read failed: {error}")));
            }
        }
    }
    String::from_utf8(reply)
        .map_err(|_| ShellError::Ipc("read failed: stream did not contain valid UTF-8".to_owned()))
}

fn append_reply_chunk(
    reply: &mut Vec<u8>,
    chunk: &[u8],
    max_reply_bytes: usize,
) -> Result<(), ShellError> {
    if chunk.len() > max_reply_bytes.saturating_sub(reply.len()) {
        return Err(ShellError::Ipc(format!(
            "read failed: reply exceeded the {max_reply_bytes}-byte ceiling"
        )));
    }
    let required = reply.len() + chunk.len();
    if required > reply.capacity() {
        let doubled = reply.capacity().saturating_mul(2);
        let target = doubled
            .max(READ_CHUNK_BYTES)
            .max(required)
            .min(max_reply_bytes);
        reply.reserve_exact(target - reply.len());
    }
    reply.extend_from_slice(chunk);
    Ok(())
}

fn wait_until_ready(
    fd: RawFd,
    events: libc::c_short,
    deadline: Instant,
    leg: &str,
    stopping: Option<&AtomicBool>,
) -> Result<(), ShellError> {
    loop {
        ensure_running(stopping)?;
        let remaining = remaining_until(deadline, leg)?;
        let slice = match stopping {
            Some(_) => remaining.min(STOP_POLL_SLICE),
            None => remaining,
        };
        let mut descriptor = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut descriptor, 1, poll_timeout_ms(slice)) };
        if ready > 0 {
            ensure_running(stopping)?;
            return Ok(());
        }
        if ready == 0 {
            if stopping.is_none() || Instant::now() >= deadline {
                return Err(timeout_error(leg));
            }
            continue;
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(ShellError::Ipc(format!("{leg} failed: {error}")));
    }
}

fn poll_timeout_ms(remaining: Duration) -> libc::c_int {
    let millis = remaining.as_micros().div_ceil(1000).max(1);
    millis.min(libc::c_int::MAX as u128) as libc::c_int
}

fn remaining_until(deadline: Instant, leg: &str) -> Result<Duration, ShellError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(timeout_error(leg));
    }
    Ok(remaining)
}

fn timeout_error(leg: &str) -> ShellError {
    ShellError::Ipc(format!("{leg} timed out"))
}
