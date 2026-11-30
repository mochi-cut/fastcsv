//! Cross-platform single-instance coordination and file-open forwarding.
//!
//! File managers launch `fastcsv --reuse-window <paths...>` so double-clicking a CSV/TSV opens a new
//! tab in the existing window and focuses it. Plain CLI invocations (`fastcsv [paths...]`) open a new
//! window while still hosting the IPC listener if none is active yet.

use std::{
    collections::VecDeque,
    future::poll_fn,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    task::{Poll, Waker},
};

/// Protocol header: 4-byte magic followed by version byte `1`.
const MAGIC: &[u8; 5] = b"FCSV\x01";
#[cfg(unix)]
const TAG_UNIX_BYTES: u8 = 0x01;
#[cfg(windows)]
const TAG_WINDOWS_UTF16: u8 = 0x02;
const TAG_UTF8: u8 = 0x03;
const ACK_BYTE: u8 = b'K';

const MAX_PATHS: usize = 4096;
const MAX_PATH_BYTES: usize = 65_536;
const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// A request for the primary window to open zero or more paths as tabs and bring itself to the front.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub paths: Vec<PathBuf>,
}

struct ChannelInner {
    queue: VecDeque<OpenRequest>,
    waker: Option<Waker>,
    senders: usize,
    receiver_dropped: bool,
}

/// Sender half of the pure-`std` async wakeup channel feeding `Workspace`.
pub struct RequestSender {
    inner: Arc<Mutex<ChannelInner>>,
}

impl Clone for RequestSender {
    fn clone(&self) -> Self {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.senders += 1;
        Self { inner: Arc::clone(&self.inner) }
    }
}

impl Drop for RequestSender {
    fn drop(&mut self) {
        let waker = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.senders = inner.senders.saturating_sub(1);
            if inner.senders == 0 { inner.waker.take() } else { None }
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl RequestSender {
    /// Queues `request` and wakes the waiting receiver. Returns `false` if the receiver has been dropped.
    pub fn send(&self, request: OpenRequest) -> bool {
        let waker = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.receiver_dropped {
                return false;
            }
            inner.queue.push_back(request);
            inner.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
        true
    }
}

/// Receiver half awaited on GPUI's foreground executor without polling or blocking executor threads.
pub struct RequestReceiver {
    inner: Arc<Mutex<ChannelInner>>,
}

impl Drop for RequestReceiver {
    fn drop(&mut self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.receiver_dropped = true;
        inner.waker = None;
        inner.queue.clear();
    }
}

impl RequestReceiver {
    pub async fn recv(&mut self) -> Option<OpenRequest> {
        poll_fn(|cx| {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(request) = inner.queue.pop_front() {
                return Poll::Ready(Some(request));
            }
            if inner.senders == 0 {
                return Poll::Ready(None);
            }
            inner.waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }
}

pub fn request_channel() -> (RequestSender, RequestReceiver) {
    let inner =
        Arc::new(Mutex::new(ChannelInner { queue: VecDeque::new(), waker: None, senders: 1, receiver_dropped: false }));
    (RequestSender { inner: Arc::clone(&inner) }, RequestReceiver { inner })
}

/// Idempotent handle for stopping the IPC listener and cleaning up its OS endpoint on app quit.
#[derive(Clone)]
pub struct ShutdownHandle {
    #[cfg(unix)]
    inner: Arc<unix_ipc::ShutdownState>,
    #[cfg(windows)]
    inner: Arc<windows_ipc::ShutdownState>,
    #[cfg(not(any(unix, windows)))]
    _private: (),
}

impl ShutdownHandle {
    pub fn shutdown(&self) {
        #[cfg(unix)]
        self.inner.shutdown();
        #[cfg(windows)]
        self.inner.shutdown();
    }
}

/// RAII guard owning the IPC listener endpoint. Dropping it stops the listener and cleans up resources.
pub struct InstanceGuard {
    shutdown: ShutdownHandle,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl InstanceGuard {
    pub fn shutdown_handle(&self) -> ShutdownHandle {
        self.shutdown.clone()
    }
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        self.shutdown.shutdown();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Outcome of single-instance coordination at process startup.
pub enum Startup {
    /// Paths were forwarded to an already-running primary instance; this process should exit cleanly.
    Forwarded,
    /// This process owns the IPC endpoint and will receive future forwarded open requests.
    Primary(InstanceGuard),
    /// Run as an independent window without claiming or removing the IPC endpoint.
    Standalone,
}

/// Coordinates startup IPC according to `reuse_window`:
///
/// - When `reuse_window` is `true`, resolves `paths` against the current working directory and forwards
///   them to an existing instance if one is listening; otherwise binds as the primary instance.
/// - When `reuse_window` is `false`, never forwards (always opens a new window), but still binds as the
///   primary listener if no live instance currently owns the endpoint.
pub fn startup(reuse_window: bool, paths: &[PathBuf], tx: RequestSender) -> Startup {
    let resolved = if reuse_window { resolve_paths(paths) } else { Vec::new() };
    #[cfg(unix)]
    {
        unix_ipc::startup(reuse_window, &resolved, tx)
    }
    #[cfg(windows)]
    {
        windows_ipc::startup(reuse_window, &resolved, tx)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (resolved, tx);
        Startup::Standalone
    }
}

/// Resolves relative paths against the invoking process's current working directory without requiring
/// files to exist or following symlinks.
pub fn resolve_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths.iter().map(|path| std::path::absolute(path).unwrap_or_else(|_| path.clone())).collect()
}

/// Converts OS file-open URLs (e.g. `file:///path/to/data%201.csv` from macOS Finder) into local paths.
pub fn urls_to_paths(urls: &[String]) -> Vec<PathBuf> {
    urls.iter().filter_map(|url| parse_file_url(url)).collect()
}

fn parse_file_url(url: &str) -> Option<PathBuf> {
    let Some(rest) = url.strip_prefix("file://") else {
        // Accept raw absolute Unix paths if a platform ever passes one directly.
        if !url.contains("://") && url.starts_with('/') {
            return Some(PathBuf::from(url));
        }
        return None;
    };

    // Strip RFC 8089 query/fragment before percent-decoding literal `%3F` / `%23` in filenames.
    let without_query = rest.split(['?', '#']).next().unwrap_or("");

    #[cfg(windows)]
    {
        parse_windows_file_url_body(without_query).map(PathBuf::from)
    }
    #[cfg(unix)]
    {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};

        let path_part = strip_local_file_authority(without_query)?;
        let bytes = percent_decode(path_part)?;
        if bytes.is_empty() {
            return None;
        }
        Some(PathBuf::from(OsString::from_vec(bytes)))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let path_part = strip_local_file_authority(without_query)?;
        let bytes = percent_decode(path_part)?;
        let text = String::from_utf8(bytes).ok()?;
        (!text.is_empty()).then(|| PathBuf::from(text))
    }
}

fn strip_localhost(rest: &str) -> Option<&str> {
    let (host, _) = rest.split_once('/')?;
    host.eq_ignore_ascii_case("localhost").then(|| &rest[host.len()..])
}

#[cfg(not(windows))]
fn strip_local_file_authority(rest: &str) -> Option<&str> {
    if rest.starts_with('/') { Some(rest) } else { strip_localhost(rest) }
}

#[cfg(any(windows, test))]
fn parse_windows_file_url_body(rest: &str) -> Option<String> {
    let (is_unc, raw_path) = if rest.starts_with('/') {
        (false, rest)
    } else if let Some(path) = strip_localhost(rest) {
        (false, path)
    } else if !rest.is_empty() {
        // UNC file URL: `file://server/share/file.csv` -> `\\server\share\file.csv`.
        (true, rest)
    } else {
        return None;
    };

    let decoded = String::from_utf8(percent_decode(raw_path)?).ok()?;
    if decoded.is_empty() {
        return None;
    }

    if is_unc {
        return Some(format!(r"\\{}", decoded.replace('/', r"\")));
    }

    let bytes = decoded.as_bytes();
    let trimmed = if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        &decoded[1..]
    } else {
        decoded.as_str()
    };
    Some(trimmed.replace('/', r"\"))
}

fn percent_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Encodes `paths` into a length-prefixed binary request frame.
fn encode_request(paths: &[PathBuf]) -> io::Result<Vec<u8>> {
    if paths.len() > MAX_PATHS {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "too many paths in IPC request"));
    }

    let mut buf = Vec::with_capacity(10 + paths.len() * 64);
    buf.extend_from_slice(MAGIC);
    buf.push(native_path_tag());
    buf.extend_from_slice(&(paths.len() as u32).to_le_bytes());

    let mut total_payload = 0usize;
    for path in paths {
        let encoded = encode_native_path(path)?;
        if encoded.len() > MAX_PATH_BYTES {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "path exceeds IPC limit"));
        }
        total_payload = total_payload.saturating_add(encoded.len());
        if total_payload > MAX_MESSAGE_BYTES {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "IPC message exceeds size limit"));
        }
        buf.extend_from_slice(&(encoded.len() as u32).to_le_bytes());
        buf.extend_from_slice(&encoded);
    }
    Ok(buf)
}

/// Reads and decodes a request frame. Returns `Ok(None)` on a clean 0-byte EOF (liveness probe or shutdown).
fn decode_request(reader: &mut impl Read) -> io::Result<Option<Vec<PathBuf>>> {
    let mut first = [0u8; 1];
    loop {
        match reader.read(&mut first) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }

    let mut rest = [0u8; 4];
    reader.read_exact(&mut rest)?;
    let header = [first[0], rest[0], rest[1], rest[2], rest[3]];
    if &header != MAGIC {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid IPC magic or protocol version"));
    }

    let mut meta = [0u8; 5];
    reader.read_exact(&mut meta)?;
    let tag = meta[0];
    let count = u32::from_le_bytes([meta[1], meta[2], meta[3], meta[4]]) as usize;
    if count > MAX_PATHS {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "IPC path count exceeds limit"));
    }

    let mut paths = Vec::with_capacity(count);
    let mut total_payload = 0usize;
    for _ in 0..count {
        let mut len_bytes = [0u8; 4];
        reader.read_exact(&mut len_bytes)?;
        let len = u32::from_le_bytes(len_bytes) as usize;
        if len > MAX_PATH_BYTES {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "IPC path length exceeds limit"));
        }
        total_payload = total_payload.saturating_add(len);
        if total_payload > MAX_MESSAGE_BYTES {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "IPC message size exceeds limit"));
        }
        let mut raw = vec![0u8; len];
        reader.read_exact(&mut raw)?;
        paths.push(decode_path(tag, raw)?);
    }

    Ok(Some(paths))
}

fn native_path_tag() -> u8 {
    #[cfg(unix)]
    {
        TAG_UNIX_BYTES
    }
    #[cfg(windows)]
    {
        TAG_WINDOWS_UTF16
    }
    #[cfg(not(any(unix, windows)))]
    {
        TAG_UTF8
    }
}

fn encode_native_path(path: &Path) -> io::Result<Vec<u8>> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        Ok(path.as_os_str().as_bytes().to_vec())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt as _;
        let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        let mut bytes = Vec::with_capacity(wide.len() * 2);
        for unit in wide {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        Ok(bytes)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let text = path
            .to_str()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "non-UTF-8 path unsupported on this target"))?;
        Ok(text.as_bytes().to_vec())
    }
}

fn decode_path(tag: u8, raw: Vec<u8>) -> io::Result<PathBuf> {
    match tag {
        #[cfg(unix)]
        TAG_UNIX_BYTES => {
            use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};
            Ok(PathBuf::from(OsString::from_vec(raw)))
        }
        #[cfg(windows)]
        TAG_WINDOWS_UTF16 => {
            use std::{ffi::OsString, os::windows::ffi::OsStringExt as _};
            let (units, remainder) = raw.as_chunks::<2>();
            if !remainder.is_empty() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "odd UTF-16 byte length"));
            }
            let wide: Vec<u16> = units.iter().copied().map(u16::from_le_bytes).collect();
            Ok(PathBuf::from(OsString::from_wide(&wide)))
        }
        TAG_UTF8 => {
            let text =
                String::from_utf8(raw).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid UTF-8 path"))?;
            Ok(PathBuf::from(text))
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "unsupported IPC path encoding tag")),
    }
}

fn handle_client_stream(stream: &mut (impl Read + Write), tx: &RequestSender) {
    match decode_request(stream) {
        Ok(Some(paths)) => {
            if tx.send(OpenRequest { paths }) {
                let _ = stream.write_all(&[ACK_BYTE]);
                let _ = stream.flush();
            }
        }
        Ok(None) => {
            // Silent 0-byte disconnect (liveness probe or shutdown wakeup).
        }
        Err(e) => {
            log::warn!("ignoring malformed single-instance IPC request: {e}");
        }
    }
}

#[cfg(unix)]
mod unix_ipc {
    use std::{
        io::{self, Read as _, Write as _},
        net::Shutdown,
        os::unix::{
            fs::{MetadataExt as _, PermissionsExt as _},
            net::{UnixListener, UnixStream},
        },
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    use super::{
        ACK_BYTE, InstanceGuard, RequestSender, ShutdownHandle, Startup, encode_request, handle_client_stream,
    };

    const IO_TIMEOUT: Duration = Duration::from_secs(2);
    const MAX_UNIX_SOCKET_PATH_BYTES: usize = 96;

    unsafe extern "C" {
        fn geteuid() -> std::ffi::c_uint;
    }

    fn current_uid() -> u32 {
        // SAFETY: POSIX `geteuid()` has no preconditions and cannot fail.
        unsafe { geteuid() }
    }

    pub(super) struct ShutdownState {
        path: PathBuf,
        dev: u64,
        ino: u64,
        stopped: AtomicBool,
    }

    impl ShutdownState {
        pub(super) fn shutdown(&self) {
            if self.stopped.swap(true, Ordering::AcqRel) {
                return;
            }
            // Unblock the accept thread before unlinking so it observes `stopped == true` and exits.
            let _ = UnixStream::connect(&self.path);
            // Remove only if the path still refers to the exact socket inode we bound.
            if let Ok(meta) = std::fs::symlink_metadata(&self.path)
                && meta.dev() == self.dev
                && meta.ino() == self.ino
            {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    pub(super) fn startup(reuse_window: bool, resolved_paths: &[PathBuf], tx: RequestSender) -> Startup {
        let socket_path = match default_socket_path() {
            Ok(path) => path,
            Err(e) => {
                log::warn!("single-instance socket path unavailable: {e}");
                return Startup::Standalone;
            }
        };
        startup_at(&socket_path, reuse_window, resolved_paths, tx)
    }

    pub(super) fn startup_at(
        socket_path: &Path,
        reuse_window: bool,
        resolved_paths: &[PathBuf],
        tx: RequestSender,
    ) -> Startup {
        if reuse_window {
            if try_send(socket_path, resolved_paths).is_ok() {
                return Startup::Forwarded;
            }
            match bind_with_recovery(socket_path, reuse_window, resolved_paths, tx) {
                BindOutcome::Bound(guard) => Startup::Primary(guard),
                BindOutcome::Forwarded => Startup::Forwarded,
                BindOutcome::Unavailable => Startup::Standalone,
            }
        } else {
            match bind_with_recovery(socket_path, false, &[], tx) {
                BindOutcome::Bound(guard) => Startup::Primary(guard),
                BindOutcome::Forwarded | BindOutcome::Unavailable => Startup::Standalone,
            }
        }
    }

    enum BindOutcome {
        Bound(InstanceGuard),
        Forwarded,
        Unavailable,
    }

    fn bind_with_recovery(
        socket_path: &Path,
        reuse_window: bool,
        resolved_paths: &[PathBuf],
        tx: RequestSender,
    ) -> BindOutcome {
        match bind_listener(socket_path) {
            Ok((listener, dev, ino)) => return BindOutcome::Bound(spawn_listener(socket_path, listener, dev, ino, tx)),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {}
            Err(e) => {
                log::warn!("failed to bind single-instance socket {}: {e}", socket_path.display());
                return BindOutcome::Unavailable;
            }
        }

        // Socket file already exists: check if an active primary owns it or if it is stale.
        if reuse_window {
            match try_send(socket_path, resolved_paths) {
                Ok(()) => return BindOutcome::Forwarded,
                Err(e) if is_stale_connect_error(&e) => {}
                Err(e) => {
                    log::warn!("failed to forward to existing instance at {}: {e}", socket_path.display());
                    return BindOutcome::Unavailable;
                }
            }
        } else if is_socket_live(socket_path) {
            return BindOutcome::Unavailable;
        }

        // Confirmed stale: remove and retry binding once.
        let _ = std::fs::remove_file(socket_path);
        match bind_listener(socket_path) {
            Ok((listener, dev, ino)) => BindOutcome::Bound(spawn_listener(socket_path, listener, dev, ino, tx)),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse && reuse_window => {
                // Another instance won the bind race simultaneously; forward to it.
                if try_send(socket_path, resolved_paths).is_ok() {
                    BindOutcome::Forwarded
                } else {
                    BindOutcome::Unavailable
                }
            }
            Err(e) => {
                log::warn!("failed to bind single-instance socket {} after recovery: {e}", socket_path.display());
                BindOutcome::Unavailable
            }
        }
    }

    fn bind_listener(socket_path: &Path) -> io::Result<(UnixListener, u64, u64)> {
        let listener = UnixListener::bind(socket_path)?;
        if let Err(e) = std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600)) {
            log::warn!("failed to set 0600 permissions on {}: {e}", socket_path.display());
        }
        let meta = std::fs::symlink_metadata(socket_path)?;
        Ok((listener, meta.dev(), meta.ino()))
    }

    fn spawn_listener(
        socket_path: &Path,
        listener: UnixListener,
        dev: u64,
        ino: u64,
        tx: RequestSender,
    ) -> InstanceGuard {
        let state =
            Arc::new(ShutdownState { path: socket_path.to_path_buf(), dev, ino, stopped: AtomicBool::new(false) });
        let thread_state = Arc::clone(&state);
        let thread = std::thread::Builder::new()
            .name("fastcsv-ipc".into())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if thread_state.stopped.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(mut stream) = incoming else { continue };
                    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
                    handle_client_stream(&mut stream, &tx);
                }
            })
            .ok();
        InstanceGuard { shutdown: ShutdownHandle { inner: state }, thread }
    }

    fn try_send(socket_path: &Path, paths: &[PathBuf]) -> io::Result<()> {
        let payload = encode_request(paths)?;
        let mut stream = UnixStream::connect(socket_path)?;
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        stream.write_all(&payload)?;
        let _ = stream.shutdown(Shutdown::Write);
        let mut ack = [0u8; 1];
        stream.read_exact(&mut ack)?;
        if ack[0] != ACK_BYTE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected IPC ack byte"));
        }
        Ok(())
    }

    fn is_socket_live(socket_path: &Path) -> bool {
        match UnixStream::connect(socket_path) {
            Ok(_stream) => true,
            Err(e) => !is_stale_connect_error(&e),
        }
    }

    fn is_stale_connect_error(err: &io::Error) -> bool {
        matches!(err.kind(), io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound)
    }

    fn default_socket_path() -> io::Result<PathBuf> {
        let uid = current_uid();
        if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR")
            && !runtime_dir.is_empty()
        {
            let dir = PathBuf::from(runtime_dir);
            if let Ok(meta) = std::fs::symlink_metadata(&dir)
                && meta.is_dir()
                && meta.uid() == uid
            {
                let candidate = dir.join("fastcsv.sock");
                if socket_path_fits(&candidate) {
                    return Ok(candidate);
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("fastcsv-{uid}"));
        ensure_private_dir(&dir, uid)?;
        let candidate = dir.join("fastcsv.sock");
        if socket_path_fits(&candidate) {
            return Ok(candidate);
        }

        let fallback_dir = PathBuf::from(format!("/tmp/fastcsv-{uid}"));
        ensure_private_dir(&fallback_dir, uid)?;
        Ok(fallback_dir.join("fastcsv.sock"))
    }

    fn ensure_private_dir(dir: &Path, uid: u32) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let meta = std::fs::symlink_metadata(dir)?;
        if !meta.is_dir() || meta.uid() != uid {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "IPC runtime directory not owned by user"));
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        Ok(())
    }

    fn socket_path_fits(path: &Path) -> bool {
        use std::os::unix::ffi::OsStrExt as _;
        path.as_os_str().as_bytes().len() <= MAX_UNIX_SOCKET_PATH_BYTES
    }
}

#[cfg(windows)]
mod windows_ipc {
    use std::{
        ffi::{OsStr, c_void},
        io::{self, Read, Write},
        os::windows::ffi::OsStrExt as _,
        path::PathBuf,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    use super::{
        ACK_BYTE, InstanceGuard, RequestSender, ShutdownHandle, Startup, encode_request, handle_client_stream,
    };

    const INVALID_HANDLE_VALUE: isize = -1;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;

    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;

    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_BROKEN_PIPE: u32 = 109;
    const ERROR_PIPE_BUSY: u32 = 231;
    const ERROR_PIPE_CONNECTED: u32 = 535;

    const PIPE_BUFFER_OUT: u32 = 4096;
    const PIPE_BUFFER_IN: u32 = 65_536;
    const PIPE_DEFAULT_TIMEOUT_MS: u32 = 2000;
    const CONNECT_DEADLINE: Duration = Duration::from_secs(2);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *mut c_void,
        ) -> isize;
        fn ConnectNamedPipe(h_named_pipe: isize, lp_overlapped: *mut c_void) -> i32;
        fn DisconnectNamedPipe(h_named_pipe: isize) -> i32;
        fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: u32) -> i32;
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *mut c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: isize,
        ) -> isize;
        fn ReadFile(
            h_file: isize,
            lp_buffer: *mut u8,
            n_number_of_bytes_to_read: u32,
            lp_number_of_bytes_read: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        fn WriteFile(
            h_file: isize,
            lp_buffer: *const u8,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        fn FlushFileBuffers(h_file: isize) -> i32;
        fn CloseHandle(h_object: isize) -> i32;
        fn GetLastError() -> u32;
        fn GetCurrentProcessId() -> u32;
        fn ProcessIdToSessionId(dw_process_id: u32, p_session_id: *mut u32) -> i32;
    }

    struct OwnedHandle(isize);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if self.0 != 0 && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: `self.0` is an exclusively owned valid Win32 handle.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    struct PipeIo(isize);

    impl Read for PipeIo {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let len = buf.len().min(u32::MAX as usize) as u32;
            let mut bytes_read = 0u32;
            // SAFETY: `self.0` is a valid pipe handle and `buf` is valid for `len` writable bytes.
            let ok = unsafe { ReadFile(self.0, buf.as_mut_ptr(), len, &mut bytes_read, std::ptr::null_mut()) };
            if ok != 0 {
                return Ok(bytes_read as usize);
            }
            // SAFETY: `GetLastError` reads the calling thread's Win32 error code.
            let err = unsafe { GetLastError() };
            if err == ERROR_BROKEN_PIPE {
                return Ok(0);
            }
            Err(io::Error::from_raw_os_error(err as i32))
        }
    }

    impl Write for PipeIo {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let len = buf.len().min(u32::MAX as usize) as u32;
            let mut written = 0u32;
            // SAFETY: `self.0` is a valid pipe handle and `buf` is valid for `len` readable bytes.
            let ok = unsafe { WriteFile(self.0, buf.as_ptr(), len, &mut written, std::ptr::null_mut()) };
            if ok != 0 {
                return Ok(written as usize);
            }
            // SAFETY: `GetLastError` reads the calling thread's Win32 error code.
            let err = unsafe { GetLastError() };
            Err(io::Error::from_raw_os_error(err as i32))
        }

        fn flush(&mut self) -> io::Result<()> {
            // SAFETY: `self.0` is a valid pipe handle.
            let ok = unsafe { FlushFileBuffers(self.0) };
            if ok != 0 {
                return Ok(());
            }
            // SAFETY: `GetLastError` reads the calling thread's Win32 error code.
            let err = unsafe { GetLastError() };
            Err(io::Error::from_raw_os_error(err as i32))
        }
    }

    pub(super) struct ShutdownState {
        pipe_name_wide: Vec<u16>,
        stopped: AtomicBool,
    }

    impl ShutdownState {
        pub(super) fn shutdown(&self) {
            if self.stopped.swap(true, Ordering::AcqRel) {
                return;
            }
            // Connect and immediately close a transient client handle to unblock `ConnectNamedPipe`.
            // SAFETY: `pipe_name_wide` is NUL-terminated UTF-16.
            let handle = unsafe {
                CreateFileW(
                    self.pipe_name_wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    std::ptr::null_mut(),
                    OPEN_EXISTING,
                    0,
                    0,
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                // SAFETY: `handle` was just returned by `CreateFileW`.
                unsafe {
                    let _ = CloseHandle(handle);
                }
            }
        }
    }

    pub(super) fn startup(reuse_window: bool, resolved_paths: &[PathBuf], tx: RequestSender) -> Startup {
        let pipe_name = default_pipe_name();
        startup_on(&pipe_name, reuse_window, resolved_paths, tx)
    }

    pub(super) fn startup_on(
        pipe_name: &str,
        reuse_window: bool,
        resolved_paths: &[PathBuf],
        tx: RequestSender,
    ) -> Startup {
        let wide = to_wide_nul(pipe_name);
        if reuse_window {
            if try_send(&wide, resolved_paths).is_ok() {
                return Startup::Forwarded;
            }
            match create_first_pipe(&wide) {
                Ok(pipe) => Startup::Primary(spawn_listener(wide, pipe, tx)),
                Err(ERROR_ACCESS_DENIED | ERROR_PIPE_BUSY) => {
                    // Another instance created the pipe concurrently; forward to it.
                    if try_send(&wide, resolved_paths).is_ok() { Startup::Forwarded } else { Startup::Standalone }
                }
                Err(code) => {
                    log::warn!("failed to create named pipe {pipe_name}: win32 error {code}");
                    Startup::Standalone
                }
            }
        } else {
            match create_first_pipe(&wide) {
                Ok(pipe) => Startup::Primary(spawn_listener(wide, pipe, tx)),
                Err(ERROR_ACCESS_DENIED | ERROR_PIPE_BUSY) => Startup::Standalone,
                Err(code) => {
                    log::warn!("failed to create named pipe {pipe_name}: win32 error {code}");
                    Startup::Standalone
                }
            }
        }
    }

    fn create_first_pipe(wide_name: &[u16]) -> Result<OwnedHandle, u32> {
        // SAFETY: `wide_name` is NUL-terminated UTF-16; all flag values are standard Win32 constants.
        let handle = unsafe {
            CreateNamedPipeW(
                wide_name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                PIPE_BUFFER_OUT,
                PIPE_BUFFER_IN,
                PIPE_DEFAULT_TIMEOUT_MS,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            // SAFETY: `GetLastError` reads the calling thread's Win32 error code.
            return Err(unsafe { GetLastError() });
        }
        Ok(OwnedHandle(handle))
    }

    fn spawn_listener(pipe_name_wide: Vec<u16>, pipe: OwnedHandle, tx: RequestSender) -> InstanceGuard {
        let state = Arc::new(ShutdownState { pipe_name_wide, stopped: AtomicBool::new(false) });
        let thread_state = Arc::clone(&state);
        let thread = std::thread::Builder::new()
            .name("fastcsv-ipc".into())
            .spawn(move || {
                // Move the whole handle in. The body only reads `pipe.0`, so the closure would otherwise
                // capture just that copied integer, and `pipe` would drop (closing the pipe) as soon as
                // `spawn_listener` returned, leaving no primary to forward to.
                let pipe = pipe;
                while !thread_state.stopped.load(Ordering::Acquire) {
                    // SAFETY: `pipe.0` is an exclusively owned valid server named-pipe handle.
                    let connected = unsafe { ConnectNamedPipe(pipe.0, std::ptr::null_mut()) };
                    if connected == 0 {
                        // SAFETY: `GetLastError` reads the calling thread's Win32 error code.
                        let err = unsafe { GetLastError() };
                        if err != ERROR_PIPE_CONNECTED {
                            if !thread_state.stopped.load(Ordering::Acquire) {
                                log::warn!("ConnectNamedPipe failed with win32 error {err}");
                            }
                            break;
                        }
                    }

                    if thread_state.stopped.load(Ordering::Acquire) {
                        // SAFETY: `pipe.0` is a valid connected server pipe handle.
                        unsafe {
                            let _ = DisconnectNamedPipe(pipe.0);
                        }
                        break;
                    }

                    let mut io = PipeIo(pipe.0);
                    handle_client_stream(&mut io, &tx);

                    // SAFETY: `pipe.0` is a valid server pipe handle ready to reset for the next client.
                    unsafe {
                        let _ = DisconnectNamedPipe(pipe.0);
                    }
                }
            })
            .ok();
        InstanceGuard { shutdown: ShutdownHandle { inner: state }, thread }
    }

    fn try_send(wide_name: &[u16], paths: &[PathBuf]) -> io::Result<()> {
        let payload = encode_request(paths)?;
        let deadline = Instant::now() + CONNECT_DEADLINE;
        let client = loop {
            // SAFETY: `wide_name` is NUL-terminated UTF-16.
            let handle = unsafe {
                CreateFileW(
                    wide_name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    std::ptr::null_mut(),
                    OPEN_EXISTING,
                    0,
                    0,
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                break OwnedHandle(handle);
            }
            // SAFETY: `GetLastError` reads the calling thread's Win32 error code.
            let err = unsafe { GetLastError() };
            if err == ERROR_FILE_NOT_FOUND {
                return Err(io::Error::new(io::ErrorKind::NotFound, "named pipe not found"));
            }
            if err == ERROR_PIPE_BUSY {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "named pipe stayed busy"));
                };
                let wait_ms = remaining.as_millis().clamp(1, 500) as u32;
                // SAFETY: `wide_name` is NUL-terminated UTF-16.
                let _ = unsafe { WaitNamedPipeW(wide_name.as_ptr(), wait_ms) };
                continue;
            }
            return Err(io::Error::from_raw_os_error(err as i32));
        };

        let mut io = PipeIo(client.0);
        io.write_all(&payload)?;
        let mut ack = [0u8; 1];
        io.read_exact(&mut ack)?;
        if ack[0] != ACK_BYTE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected IPC ack byte"));
        }
        Ok(())
    }

    fn default_pipe_name() -> String {
        let mut session_id = 0u32;
        // SAFETY: `GetCurrentProcessId` and `ProcessIdToSessionId` are standard kernel32 queries.
        unsafe {
            let pid = GetCurrentProcessId();
            let _ = ProcessIdToSessionId(pid, &mut session_id);
        }
        let user = std::env::var_os("USERNAME").unwrap_or_default().to_string_lossy().to_lowercase();
        let domain = std::env::var_os("USERDOMAIN").unwrap_or_default().to_string_lossy().to_lowercase();
        let hash = fnv1a_64(&format!("{domain}\\{user}"));
        format!(r"\\.\pipe\fastcsv-s{session_id}-{hash:016x}")
    }

    fn fnv1a_64(input: &str) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in input.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        hash
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::Cursor,
        path::PathBuf,
        pin::pin,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        task::{Context, Poll, Wake, Waker},
    };

    use super::*;

    struct CountWaker(AtomicUsize);

    impl Wake for CountWaker {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn poll_once<F: std::future::Future>(fut: std::pin::Pin<&mut F>, counter: &Arc<CountWaker>) -> Poll<F::Output> {
        let waker = Waker::from(Arc::clone(counter));
        let mut cx = Context::from_waker(&waker);
        fut.poll(&mut cx)
    }

    #[test]
    fn protocol_roundtrip_empty_and_multiple_paths() {
        let empty = encode_request(&[]).unwrap();
        assert_eq!(decode_request(&mut Cursor::new(empty)).unwrap(), Some(vec![]));

        let paths = vec![
            PathBuf::from("/tmp/data.csv"),
            PathBuf::from("/tmp/dir with spaces/日本語.tsv"),
            PathBuf::from("/tmp/line\nbreak.csv"),
        ];
        let encoded = encode_request(&paths).unwrap();
        assert_eq!(decode_request(&mut Cursor::new(encoded)).unwrap(), Some(paths));
    }

    #[test]
    fn protocol_empty_eof_returns_none_and_bad_frames_error() {
        assert_eq!(decode_request(&mut Cursor::new(Vec::<u8>::new())).unwrap(), None);

        let bad_magic = b"NOPE\x01\x03\x00\x00\x00\x00";
        assert!(decode_request(&mut Cursor::new(bad_magic)).is_err());

        let truncated = b"FCSV\x01\x03\x01\x00\x00\x00\x05\x00\x00\x00ab";
        assert!(decode_request(&mut Cursor::new(truncated)).is_err());

        let mut huge_count = Vec::new();
        huge_count.extend_from_slice(MAGIC);
        huge_count.push(TAG_UTF8);
        huge_count.extend_from_slice(&((MAX_PATHS + 1) as u32).to_le_bytes());
        assert!(decode_request(&mut Cursor::new(huge_count)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn protocol_roundtrip_non_utf8_unix_path() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};

        let non_utf8 = PathBuf::from(OsString::from_vec(vec![b'/', b't', b'm', b'p', b'/', 0xff, 0xfe, b'.', b'c']));
        let encoded = encode_request(std::slice::from_ref(&non_utf8)).unwrap();
        assert_eq!(decode_request(&mut Cursor::new(encoded)).unwrap(), Some(vec![non_utf8]));
    }

    #[cfg(windows)]
    #[test]
    fn protocol_roundtrip_unpaired_surrogate_windows_path() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt as _};

        let weird = PathBuf::from(OsString::from_wide(&[b'C' as u16, b':' as u16, b'\\' as u16, 0xD800, b'a' as u16]));
        let encoded = encode_request(std::slice::from_ref(&weird)).unwrap();
        assert_eq!(decode_request(&mut Cursor::new(encoded)).unwrap(), Some(vec![weird]));
    }

    #[test]
    fn resolve_paths_joins_relative_and_keeps_absolute() {
        let cwd = std::env::current_dir().unwrap();
        let abs = cwd.join("already_abs.csv");
        let inputs = vec![PathBuf::from("data.csv"), PathBuf::from("sub").join("b.tsv"), abs.clone()];
        let resolved = resolve_paths(&inputs);
        assert_eq!(resolved, vec![cwd.join("data.csv"), cwd.join("sub").join("b.tsv"), abs]);
    }

    #[test]
    fn file_urls_decode_and_filter_non_file_schemes() {
        assert_eq!(parse_windows_file_url_body("/C:/Users/me/my%20file.csv"), Some(r"C:\Users\me\my file.csv".into()));
        assert_eq!(
            parse_windows_file_url_body("localhost/C:/data/%E6%97%A5%E6%9C%AC%E8%AA%9E.csv"),
            Some(r"C:\data\日本語.csv".into())
        );
        assert_eq!(parse_windows_file_url_body("server/share/a%20b.csv"), Some(r"\\server\share\a b.csv".into()));

        #[cfg(unix)]
        {
            let urls = vec![
                "file:///tmp/my%20file%20%231.csv".to_string(),
                "file://localhost/tmp/%E6%97%A5%E6%9C%AC%E8%AA%9E.csv?x=1#y".to_string(),
                "https://example.com/ignored.csv".to_string(),
                "file://remote-host/tmp/ignored.csv".to_string(),
            ];
            let expected = vec![PathBuf::from("/tmp/my file #1.csv"), PathBuf::from("/tmp/日本語.csv")];
            assert_eq!(urls_to_paths(&urls), expected);
        }
    }

    #[test]
    fn request_channel_wakes_buffers_and_closes() {
        let (tx, mut rx) = request_channel();
        let wakes = Arc::new(CountWaker(AtomicUsize::new(0)));

        // Pending registers waker; sending wakes and delivers the item.
        {
            let mut fut = pin!(rx.recv());
            assert_eq!(poll_once(fut.as_mut(), &wakes), Poll::Pending);
            assert!(tx.send(OpenRequest { paths: vec![PathBuf::from("a.csv")] }));
            assert_eq!(wakes.0.load(Ordering::SeqCst), 1);
            assert_eq!(
                poll_once(fut.as_mut(), &wakes),
                Poll::Ready(Some(OpenRequest { paths: vec![PathBuf::from("a.csv")] }))
            );
        }

        // Sending before polling buffers in FIFO order.
        assert!(tx.send(OpenRequest { paths: vec![PathBuf::from("b.csv")] }));
        assert!(tx.send(OpenRequest { paths: vec![] }));
        {
            let mut fut = pin!(rx.recv());
            assert_eq!(
                poll_once(fut.as_mut(), &wakes),
                Poll::Ready(Some(OpenRequest { paths: vec![PathBuf::from("b.csv")] }))
            );
        }
        {
            let mut fut = pin!(rx.recv());
            assert_eq!(poll_once(fut.as_mut(), &wakes), Poll::Ready(Some(OpenRequest { paths: vec![] })));
        }

        // Dropping the last sender wakes a pending receiver and yields `None`.
        {
            let mut fut = pin!(rx.recv());
            assert_eq!(poll_once(fut.as_mut(), &wakes), Poll::Pending);
            drop(tx);
            assert_eq!(wakes.0.load(Ordering::SeqCst), 2);
            assert_eq!(poll_once(fut.as_mut(), &wakes), Poll::Ready(None));
        }

        // Sending after receiver drop returns `false`.
        let (tx2, rx2) = request_channel();
        drop(rx2);
        assert!(!tx2.send(OpenRequest { paths: vec![] }));
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_handoff_probe_and_stale_recovery() {
        use std::os::unix::{fs::PermissionsExt as _, net::UnixListener};

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("fastcsv.sock");

        // 1. Create a stale socket file (bound then listener dropped without unlinking).
        {
            let _stale = UnixListener::bind(&sock).unwrap();
        }
        assert!(sock.exists());

        // 2. Primary recovers the stale socket and sets 0600 permissions.
        let (tx, mut rx) = request_channel();
        let Startup::Primary(guard) = unix_ipc::startup_at(&sock, true, &[], tx) else {
            panic!("expected Primary after recovering stale socket");
        };
        let mode = std::fs::symlink_metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        // 3. Default CLI launch (reuse_window = false) runs standalone without removing or waking primary.
        let (cli_tx, _cli_rx) = request_channel();
        assert!(matches!(unix_ipc::startup_at(&sock, false, &[], cli_tx), Startup::Standalone));
        assert!(sock.exists());

        // 4. File-manager launch (reuse_window = true) forwards paths to the primary.
        let (fwd_tx, _fwd_rx) = request_channel();
        let sent = vec![PathBuf::from("/tmp/one.csv"), PathBuf::from("/tmp/two.tsv")];
        assert!(matches!(unix_ipc::startup_at(&sock, true, &sent, fwd_tx), Startup::Forwarded));

        let wakes = Arc::new(CountWaker(AtomicUsize::new(0)));
        let received = {
            let mut fut = pin!(rx.recv());
            match poll_once(fut.as_mut(), &wakes) {
                Poll::Ready(Some(req)) => req,
                other => panic!("expected forwarded request, got {other:?}"),
            }
        };
        assert_eq!(received.paths, sent);

        // 5. Empty reuse-window launch forwards a focus-only request.
        let (focus_tx, _focus_rx) = request_channel();
        assert!(matches!(unix_ipc::startup_at(&sock, true, &[], focus_tx), Startup::Forwarded));
        let focus_req = {
            let mut fut = pin!(rx.recv());
            match poll_once(fut.as_mut(), &wakes) {
                Poll::Ready(Some(req)) => req,
                other => panic!("expected focus request, got {other:?}"),
            }
        };
        assert!(focus_req.paths.is_empty());

        // 6. Dropping the primary guard removes the socket cleanly.
        drop(guard);
        assert!(!sock.exists());
    }

    #[cfg(windows)]
    #[test]
    fn windows_named_pipe_handoff_standalone_and_shutdown() {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let pipe_name = format!(r"\\.\pipe\fastcsv-test-{}-{id}", std::process::id());

        // 1. Primary creates the exclusive pipe.
        let (tx, mut rx) = request_channel();
        let Startup::Primary(guard) = windows_ipc::startup_on(&pipe_name, false, &[], tx) else {
            panic!("expected Primary to bind named pipe");
        };

        // 2. Default CLI launch (reuse_window = false) stays standalone.
        let (cli_tx, _cli_rx) = request_channel();
        assert!(matches!(windows_ipc::startup_on(&pipe_name, false, &[], cli_tx), Startup::Standalone));

        // 3. Reuse-window launch forwards paths to primary.
        let (fwd_tx, _fwd_rx) = request_channel();
        let sent = vec![PathBuf::from(r"C:\data\one.csv"), PathBuf::from(r"C:\data\日本語.tsv")];
        assert!(matches!(windows_ipc::startup_on(&pipe_name, true, &sent, fwd_tx), Startup::Forwarded));

        let wakes = Arc::new(CountWaker(AtomicUsize::new(0)));
        let received = {
            let mut fut = pin!(rx.recv());
            match poll_once(fut.as_mut(), &wakes) {
                Poll::Ready(Some(req)) => req,
                other => panic!("expected forwarded request, got {other:?}"),
            }
        };
        assert_eq!(received.paths, sent);

        // 4. Empty reuse-window launch forwards a focus-only request.
        let (focus_tx, _focus_rx) = request_channel();
        assert!(matches!(windows_ipc::startup_on(&pipe_name, true, &[], focus_tx), Startup::Forwarded));
        let focus_req = {
            let mut fut = pin!(rx.recv());
            match poll_once(fut.as_mut(), &wakes) {
                Poll::Ready(Some(req)) => req,
                other => panic!("expected focus request, got {other:?}"),
            }
        };
        assert!(focus_req.paths.is_empty());

        // 5. After dropping the primary guard, a new primary can bind the same pipe name cleanly.
        drop(guard);
        let (tx2, _rx2) = request_channel();
        let Startup::Primary(guard2) = windows_ipc::startup_on(&pipe_name, true, &[], tx2) else {
            panic!("expected new Primary after previous guard dropped");
        };
        drop(guard2);
    }
}
