//! Per-session state: ConPTY handles, ring buffer, event fan-out and the
//! reader thread that pumps output from the pseudo console.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::process::{Child as StdChild, ChildStdin, ChildStdout};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use portable_pty::{Child, MasterPty};
use termscope_sys::BridgeMessage;
use tokio::sync::broadcast;

use crate::{TerminalInfo, TerminalStatus};

/// Bytes kept per session for late joiners and agent polling.
pub(crate) const OUTPUT_BUFFER_LIMIT: usize = 512 * 1024;
/// Upper bound for one [`OutputBuffer::read_from`] call.
pub(crate) const MAX_OUTPUT_READ: usize = 256 * 1024;
/// Broadcast queue depth per session.
pub(crate) const EVENT_CHANNEL_CAPACITY: usize = 2048;

/// Locks a mutex, recovering the guard if another thread panicked while
/// holding it. A panicked reader must not take the whole session list down.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Events pushed to subscribers of a session.
#[derive(Debug, Clone)]
pub enum SessionEvent {
    Output {
        /// Cumulative byte offset of the first byte in `data`.
        start_offset: u64,
        /// Cumulative byte offset just past the last byte in `data`.
        end_offset: u64,
        data: Vec<u8>,
    },
    Exit {
        exit_code: Option<u32>,
    },
}

/// A slice of buffered output returned by [`crate::TerminalManager::read_output`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputSlice {
    pub data: Vec<u8>,
    /// Offset of the first byte in `data` (after clamping to the buffer window).
    pub start_offset: u64,
    /// Offset to pass as `since_offset` on the next read.
    pub next_offset: u64,
    /// Total bytes ever produced by the session.
    pub total_written: u64,
    /// Oldest offset still buffered; smaller offsets were evicted.
    pub oldest_offset: u64,
    /// True when the requested offset had already been evicted.
    pub truncated: bool,
}

/// Byte-addressed ring buffer. Offsets are cumulative byte counters, which
/// makes `since_offset` cursors stable even while old data is evicted.
#[derive(Debug)]
pub(crate) struct OutputBuffer {
    limit: usize,
    written: u64,
    start_offset: u64,
    buf: VecDeque<u8>,
}

impl OutputBuffer {
    pub(crate) fn new(limit: usize) -> Self {
        let limit = limit.max(1);
        Self {
            limit,
            written: 0,
            start_offset: 0,
            buf: VecDeque::new(),
        }
    }

    /// Appends `data` and returns the covered `(start_offset, end_offset)`.
    pub(crate) fn push(&mut self, data: &[u8]) -> (u64, u64) {
        let start = self.written;
        self.written = self.written.saturating_add(data.len() as u64);
        self.buf.extend(data.iter().copied());
        if self.buf.len() > self.limit {
            let overflow = self.buf.len() - self.limit;
            self.buf.drain(..overflow);
            self.start_offset += overflow as u64;
        }
        (start, self.written)
    }

    pub(crate) fn read_from(&self, offset: u64, max_bytes: usize) -> OutputSlice {
        let max_bytes = max_bytes.clamp(1, MAX_OUTPUT_READ);
        let total_written = self.written;
        let mut start = offset.min(total_written);
        let mut truncated = false;
        if start < self.start_offset {
            start = self.start_offset;
            truncated = true;
        }
        let skip = (start - self.start_offset) as usize;
        let available = self.buf.len().saturating_sub(skip);
        let take = available.min(max_bytes);
        let data: Vec<u8> = self.buf.iter().skip(skip).take(take).copied().collect();
        let next_offset = start + data.len() as u64;
        OutputSlice {
            data,
            start_offset: start,
            next_offset,
            total_written,
            oldest_offset: self.start_offset,
            truncated,
        }
    }
}

/// ConPTY session handles.
pub(crate) struct PtyBackend {
    /// `Some` while the session is open; taken (and dropped) on close so the
    /// pseudo console closes and the reader thread sees EOF.
    pub(crate) master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    pub(crate) writer: Mutex<Option<Box<dyn Write + Send>>>,
    pub(crate) child: Mutex<Box<dyn Child + Send + Sync>>,
}

/// External terminal mirror handles: a console-bridge helper process plus the
/// JSON pipe we feed with terminal input.
pub(crate) struct ExternalBackend {
    pub(crate) target_pid: u32,
    pub(crate) stdin: Mutex<Option<ChildStdin>>,
    pub(crate) bridge: Mutex<Option<StdChild>>,
}

pub(crate) enum Backend {
    Pty(PtyBackend),
    External(ExternalBackend),
}

pub(crate) struct SessionShared {
    pub(crate) id: String,
    pub(crate) info: Mutex<TerminalInfo>,
    pub(crate) output: Mutex<OutputBuffer>,
    pub(crate) events: broadcast::Sender<SessionEvent>,
    pub(crate) backend: Backend,
}

impl SessionShared {
    pub(crate) fn read_output(&self, since_offset: u64, max_bytes: usize) -> OutputSlice {
        lock(&self.output).read_from(since_offset, max_bytes)
    }

    pub(crate) fn send_event(&self, event: SessionEvent) {
        let _ = self.events.send(event);
    }

    /// Appends output to the ring buffer, updates `bytes_out` and notifies
    /// subscribers in one step (shared by the PTY reader and the external
    /// terminal pump).
    pub(crate) fn push_output(&self, data: Vec<u8>) {
        let (start_offset, end_offset) = lock(&self.output).push(&data);
        lock(&self.info).bytes_out = end_offset;
        self.send_event(SessionEvent::Output {
            start_offset,
            end_offset,
            data,
        });
    }

    pub(crate) fn pty(&self) -> Option<&PtyBackend> {
        match &self.backend {
            Backend::Pty(pty) => Some(pty),
            Backend::External(_) => None,
        }
    }

    /// Writes raw bytes into the pseudo console's input pipe (only meaningful
    /// for ConPTY sessions).
    pub(crate) fn write_raw(&self, bytes: &[u8]) -> std::io::Result<()> {
        let Some(pty) = self.pty() else {
            return Ok(());
        };
        let mut guard = lock(&pty.writer);
        let Some(writer) = guard.as_mut() else {
            return Ok(());
        };
        writer.write_all(bytes)?;
        writer.flush()
    }

    /// Sends user input to the session: raw bytes to the PTY or a JSON
    /// `Input` frame to the external console bridge.
    pub(crate) fn write_input(&self, data: &str) -> Result<(), String> {
        match &self.backend {
            Backend::Pty(pty) => {
                let mut guard = lock(&pty.writer);
                let Some(writer) = guard.as_mut() else {
                    return Err("terminal input is closed".to_string());
                };
                writer
                    .write_all(data.as_bytes())
                    .map_err(|err| err.to_string())?;
                writer.flush().map_err(|err| err.to_string())
            }
            Backend::External(external) => {
                let mut guard = lock(&external.stdin);
                let Some(stdin) = guard.as_mut() else {
                    return Err("external terminal is detached".to_string());
                };
                let line = serde_json::to_string(&BridgeMessage::Input {
                    data: data.to_string(),
                })
                .map_err(|err| err.to_string())?;
                stdin
                    .write_all(line.as_bytes())
                    .map_err(|err| err.to_string())?;
                stdin.write_all(b"\n").map_err(|err| err.to_string())?;
                stdin.flush().map_err(|err| err.to_string())
            }
        }
    }
}

/// Cursor position report: ConPTY (`conhost`) queries the terminal with
/// `ESC [ 6 n` while starting up and blocks until a terminal emulator answers
/// with `ESC [ row ; col R`. xterm.js answers when attached to a UI session;
/// headless sessions (agents, tests) need the backend to answer instead.
const DSR_QUERY: &[u8] = b"\x1b[6n";
const DSR_REPLY: &[u8] = b"\x1b[1;1R";

/// Counts complete `ESC [ 6 n` queries in `data`, handling queries split
/// across chunk boundaries via the `tail` carry state.
fn count_dsr_queries(tail: &mut Vec<u8>, data: &[u8]) -> usize {
    let mut combined = Vec::with_capacity(tail.len() + data.len());
    combined.extend_from_slice(tail);
    combined.extend_from_slice(data);
    let count = combined
        .windows(DSR_QUERY.len())
        .filter(|window| *window == DSR_QUERY)
        .count();
    tail.clear();
    for len in (1..DSR_QUERY.len()).rev() {
        if combined.ends_with(&DSR_QUERY[..len]) {
            tail.extend_from_slice(&DSR_QUERY[..len]);
            break;
        }
    }
    count
}

/// Spawns the thread that pumps pseudo-console output into the ring buffer.
/// It exits on EOF; exit status is handled by [`spawn_waiter`].
pub(crate) fn spawn_reader(
    shared: Arc<SessionShared>,
    mut reader: Box<dyn Read + Send>,
    answer_dsr: bool,
) {
    let thread_name = format!("termscope-pty-read-{}", shared.id);
    let spawned = thread::Builder::new().name(thread_name).spawn(move || {
        let mut buf = [0u8; 8192];
        let mut dsr_tail: Vec<u8> = Vec::new();
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let data = buf[..n].to_vec();
                    if answer_dsr {
                        let queries = count_dsr_queries(&mut dsr_tail, &data);
                        for _ in 0..queries {
                            if let Err(err) = shared.write_raw(DSR_REPLY) {
                                tracing::debug!("failed to answer cursor query: {err}");
                            }
                        }
                    }
                    shared.push_output(data);
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        tracing::debug!(session = %shared.id, "terminal reader reached EOF");
    });
    if let Err(err) = spawned {
        tracing::error!("failed to spawn terminal reader thread: {err}");
    }
}

/// Spawns the thread that waits for the shell process to exit, closes the
/// pseudo console once it has (so the reader always reaches EOF) and records
/// the exit status. Waiting here instead of in the reader thread means fast
/// one-shot commands get an exit code even though `conhost` keeps the output
/// pipe open until the pseudo console is closed.
pub(crate) fn spawn_waiter(shared: Arc<SessionShared>) {
    let thread_name = format!("termscope-pty-wait-{}", shared.id);
    let spawned = thread::Builder::new().name(thread_name).spawn(move || {
        let Some(pty) = shared.pty() else {
            return;
        };
        let exit_code = {
            let mut child = lock(&pty.child);
            match child.wait() {
                Ok(status) => Some(status.exit_code()),
                Err(_) => None,
            }
        };

        // Grace period for the reader to drain trailing output, then release
        // the pseudo console so the pipe's write end closes.
        thread::sleep(Duration::from_millis(80));
        let master = lock(&pty.master).take();
        drop(master);
        thread::sleep(Duration::from_millis(20));

        {
            let mut info = lock(&shared.info);
            if info.status == TerminalStatus::Running {
                info.status = TerminalStatus::Exited;
                info.exit_code = exit_code;
            }
        }
        shared.send_event(SessionEvent::Exit { exit_code });
    });
    if let Err(err) = spawned {
        tracing::error!("failed to spawn terminal waiter thread: {err}");
    }
}

/// Converts a mirrored external screen into an ANSI frame for xterm.js: clear,
/// paint the lines, then place the cursor at the mirrored position.
pub(crate) fn screen_to_ansi(lines: &[String], cursor_x: u16, cursor_y: u16) -> String {
    let mut out = String::from("\x1b[?25l\x1b[2J\x1b[H");
    out.push_str(&lines.join("\r\n"));
    out.push_str(&format!(
        "\x1b[{};{}H\x1b[?25h",
        cursor_y.saturating_add(1),
        cursor_x.saturating_add(1)
    ));
    out
}

/// Pumps JSON frames from an external console bridge into the session's ring
/// buffer (as ANSI screen redraws) and records exit when the bridge ends.
pub(crate) fn spawn_external_pump(shared: Arc<SessionShared>, stdout: ChildStdout) {
    let thread_name = format!("termscope-ext-{}", shared.id);
    let spawned = thread::Builder::new().name(thread_name).spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            let Ok(line) = line else { break };
            let Ok(message) = serde_json::from_str::<BridgeMessage>(&line) else {
                continue;
            };
            match message {
                BridgeMessage::Screen {
                    cols,
                    rows,
                    cursor_x,
                    cursor_y,
                    title,
                    lines,
                } => {
                    {
                        let mut info = lock(&shared.info);
                        info.cols = cols.max(1);
                        info.rows = rows.max(1);
                        let clean = title.trim();
                        if !clean.is_empty() {
                            let new_title = format!("外部终端 · {clean}");
                            if info.title != new_title {
                                info.title = new_title;
                            }
                        }
                    }
                    let ansi = screen_to_ansi(&lines, cursor_x, cursor_y);
                    shared.push_output(ansi.into_bytes());
                }
                BridgeMessage::Exit { reason } => {
                    if reason != "detached" && reason != "target_closed" {
                        let note = format!(
                            "\r\n\x1b[38;5;244m[TermScope] 外部终端接入失败/结束：{reason}\x1b[0m\r\n"
                        );
                        shared.push_output(note.into_bytes());
                    }
                }
                BridgeMessage::Input { .. } => {}
            }
        }
        {
            let mut info = lock(&shared.info);
            if info.status == TerminalStatus::Running {
                info.status = TerminalStatus::Exited;
                info.exit_code = None;
            }
        }
        shared.send_event(SessionEvent::Exit { exit_code: None });
    });
    if let Err(err) = spawned {
        tracing::error!("failed to spawn external terminal pump: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer_of(limit: usize, chunks: &[&[u8]]) -> OutputBuffer {
        let mut buffer = OutputBuffer::new(limit);
        for chunk in chunks {
            buffer.push(chunk);
        }
        buffer
    }

    #[test]
    fn reads_whole_buffer_from_zero() {
        let buffer = buffer_of(16, &[b"hello", b" world"]);
        let slice = buffer.read_from(0, 1024);
        assert_eq!(slice.data, b"hello world");
        assert_eq!(slice.start_offset, 0);
        assert_eq!(slice.next_offset, 11);
        assert_eq!(slice.total_written, 11);
        assert_eq!(slice.oldest_offset, 0);
        assert!(!slice.truncated);
    }

    #[test]
    fn cursor_reads_return_only_new_bytes() {
        let mut buffer = OutputBuffer::new(16);
        let (start, end) = buffer.push(b"abc");
        assert_eq!((start, end), (0, 3));

        let first = buffer.read_from(0, 1024);
        assert_eq!(first.data, b"abc");
        assert_eq!(first.next_offset, 3);

        let mut buffer = buffer_of(16, &[b"abc"]);
        let second = buffer.read_from(3, 1024);
        assert!(second.data.is_empty());
        assert_eq!(second.next_offset, 3);

        buffer.push(b"def");
        let third = buffer.read_from(3, 1024);
        assert_eq!(third.data, b"def");
        assert_eq!(third.next_offset, 6);
    }

    #[test]
    fn ring_evicts_oldest_and_reports_truncation() {
        let buffer = buffer_of(4, &[b"123456"]);
        let slice = buffer.read_from(0, 1024);
        assert_eq!(slice.data, b"3456");
        assert_eq!(slice.start_offset, 2);
        assert_eq!(slice.oldest_offset, 2);
        assert!(slice.truncated);
        assert_eq!(slice.total_written, 6);

        let slice = buffer.read_from(2, 1024);
        assert_eq!(slice.data, b"3456");
        assert!(!slice.truncated);
    }

    #[test]
    fn offline_cursor_clamps_and_limits_respect_max_bytes() {
        let buffer = buffer_of(16, &[b"abcdefgh"]);
        let slice = buffer.read_from(10_000, 1024);
        assert!(slice.data.is_empty());
        assert_eq!(slice.next_offset, 8);

        let slice = buffer.read_from(0, 3);
        assert_eq!(slice.data, b"abc");
        assert_eq!(slice.next_offset, 3);

        // max_bytes of zero is clamped to a single byte rather than looping.
        let slice = buffer.read_from(0, 0);
        assert_eq!(slice.data, b"a");
    }

    #[test]
    fn screen_frames_render_as_clear_paint_and_cursor() {
        let lines = vec!["C:\\> echo hi".to_string(), "hi".to_string()];
        let ansi = screen_to_ansi(&lines, 3, 1);
        assert!(ansi.starts_with("\x1b[?25l\x1b[2J\x1b[H"));
        assert!(ansi.contains("C:\\> echo hi\r\nhi"));
        assert!(ansi.ends_with("\x1b[2;4H\x1b[?25h"));
    }

    #[test]
    fn dsr_queries_are_counted_across_chunk_boundaries() {
        let mut tail = Vec::new();
        assert_eq!(count_dsr_queries(&mut tail, b"plain"), 0);
        assert_eq!(count_dsr_queries(&mut tail, b"a\x1b[6nb\x1b[6n"), 2);
        assert!(tail.is_empty());

        // Split "\x1b[6n" into single bytes: only the final byte completes it.
        let mut tail = Vec::new();
        let mut total = 0;
        for byte in b"x\x1b[6ny" {
            total += count_dsr_queries(&mut tail, &[*byte]);
        }
        assert_eq!(total, 1);

        // A suffix that only partially matches must not create phantom queries.
        let mut tail = Vec::new();
        assert_eq!(count_dsr_queries(&mut tail, b"\x1b[6"), 0);
        assert_eq!(count_dsr_queries(&mut tail, b"n"), 1);
        assert!(tail.is_empty());
        assert_eq!(count_dsr_queries(&mut tail, b"\x1b[6x"), 0);
        assert!(tail.is_empty());
    }
}
