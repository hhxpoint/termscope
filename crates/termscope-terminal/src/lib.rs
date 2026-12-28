//! ConPTY terminal session manager for TermScope.
//!
//! Each session owns a Windows pseudo console (`portable-pty`), a byte-addressed
//! output ring buffer and a broadcast channel for live consumers (desktop UI,
//! agent API). Sessions outlive their shell as `Exited` entries so callers can
//! still read the final output and exit code before closing them.
//!
//! Closing a running session terminates the shell's whole process tree
//! (deepest descendants first) using the same safety policy and PID-identity
//! checks as the process manager, then releases the pseudo console so the
//! reader thread always reaches EOF.

mod session;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde::{Deserialize, Serialize};
use termscope_core::{collect_descendant_pids, ProcessLink, SafetyPolicy};
use termscope_sys::SysError;
use thiserror::Error;
use tokio::sync::broadcast;
use uuid::Uuid;

use session::{
    lock, spawn_external_pump, spawn_reader, spawn_waiter, Backend, ExternalBackend, OutputBuffer,
    PtyBackend, SessionShared, EVENT_CHANNEL_CAPACITY, OUTPUT_BUFFER_LIMIT,
};

pub use session::{OutputSlice, SessionEvent};

pub const DEFAULT_COLS: u16 = 120;
pub const DEFAULT_ROWS: u16 = 30;
pub const MIN_COLS: u16 = 20;
pub const MAX_COLS: u16 = 400;
pub const MIN_ROWS: u16 = 5;
pub const MAX_ROWS: u16 = 200;
const DEFAULT_MAX_SESSIONS: usize = 64;

/// Parameters for creating a session. Every field is optional; omitted values
/// fall back to `%COMSPEC%` (or `TERMSCOPE_SHELL`), the default size and an
/// auto-generated title.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TerminalConfig {
    /// Shell executable (path or name on `PATH`).
    pub shell: Option<String>,
    /// Shell arguments. `powershell.exe`/`pwsh.exe` default to `-NoLogo`.
    pub args: Option<Vec<String>>,
    /// Working directory for the shell.
    pub cwd: Option<String>,
    /// Human-readable tab title.
    pub title: Option<String>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    /// Extra environment variables merged over the inherited environment.
    pub env: Option<BTreeMap<String, String>>,
    /// When `None` or `Some(true)`, the backend answers ConPTY cursor-position
    /// queries itself, so headless sessions (agents, scripts, tests) start
    /// without an attached terminal emulator. Set to `Some(false)` when a real
    /// terminal emulator (xterm.js) is attached and should answer them itself.
    pub headless: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalStatus {
    Running,
    Exited,
}

/// Where a session lives: a ConPTY owned by TermScope, or an external console
/// (Windows Terminal tab, classic console window, IDE terminal ...) mirrored
/// through the console bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalKind {
    #[default]
    ConPty,
    External,
}

/// Snapshot of a session, safe to send over HTTP/IPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalInfo {
    pub id: String,
    pub title: String,
    pub shell: String,
    pub cwd: Option<String>,
    pub created_at_ms: u64,
    /// PID of the shell process spawned inside the pseudo console.
    pub pid: Option<u32>,
    pub cols: u16,
    pub rows: u16,
    pub status: TerminalStatus,
    pub exit_code: Option<u32>,
    /// Total bytes ever produced by the session (also the output cursor end).
    pub bytes_out: u64,
    /// `conpty` for TermScope-owned shells, `external` for mirrored terminals.
    #[serde(default)]
    pub kind: TerminalKind,
}

/// Result of closing a session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseOutcome {
    pub id: String,
    /// PIDs successfully terminated (children first, shell last).
    pub killed: Vec<u32>,
    /// Human-readable notes for targets that were skipped or failed.
    pub failed: Vec<String>,
    pub removed: bool,
}

#[derive(Debug, Error)]
pub enum TerminalError {
    #[error("terminal session '{0}' not found")]
    NotFound(String),
    #[error("too many terminal sessions (limit {0}); close one first")]
    TooManySessions(usize),
    #[error("failed to spawn terminal: {0}")]
    Spawn(String),
    #[error("terminal I/O error: {0}")]
    Io(String),
    #[error("terminal session '{0}' has already exited")]
    Exited(String),
    #[error("invalid terminal size {cols}x{rows}")]
    InvalidSize { cols: u16, rows: u16 },
}

/// Thread-safe registry of terminal sessions.
pub struct TerminalManager {
    sessions: RwLock<HashMap<String, Arc<SessionShared>>>,
    policy: SafetyPolicy,
    self_pid: u32,
    max_sessions: usize,
    /// Executable that implements `--console-bridge <pid>` (TermScope.exe or
    /// termscope-cli.exe); defaults to the current executable.
    bridge_exe: PathBuf,
}

impl Default for TerminalManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalManager {
    pub fn new() -> Self {
        Self::with_max_sessions(DEFAULT_MAX_SESSIONS)
    }

    pub fn with_max_sessions(max_sessions: usize) -> Self {
        let bridge_exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("TermScope.exe"));
        Self {
            sessions: RwLock::new(HashMap::new()),
            policy: SafetyPolicy::windows_default(),
            self_pid: std::process::id(),
            max_sessions: max_sessions.max(1),
            bridge_exe,
        }
    }

    /// Overrides the executable used to spawn external console bridges.
    pub fn with_bridge_exe(mut self, bridge_exe: impl Into<PathBuf>) -> Self {
        self.bridge_exe = bridge_exe.into();
        self
    }

    fn read_sessions(&self) -> RwLockReadGuard<'_, HashMap<String, Arc<SessionShared>>> {
        self.sessions
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn write_sessions(&self) -> RwLockWriteGuard<'_, HashMap<String, Arc<SessionShared>>> {
        self.sessions
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn get(&self, id: &str) -> Result<Arc<SessionShared>, TerminalError> {
        self.read_sessions()
            .get(id)
            .cloned()
            .ok_or_else(|| TerminalError::NotFound(id.to_string()))
    }

    fn next_id(&self, sessions: &HashMap<String, Arc<SessionShared>>) -> String {
        loop {
            let candidate: String = Uuid::new_v4().simple().to_string().chars().take(12).collect();
            if !sessions.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    /// Spawns a new shell inside a pseudo console.
    pub fn create(&self, config: TerminalConfig) -> Result<TerminalInfo, TerminalError> {
        let cols = config.cols.unwrap_or(DEFAULT_COLS).clamp(MIN_COLS, MAX_COLS);
        let rows = config.rows.unwrap_or(DEFAULT_ROWS).clamp(MIN_ROWS, MAX_ROWS);
        let shell = resolve_shell(config.shell.as_deref());
        let args = resolve_args(&shell, config.args);
        let title = config
            .title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| default_title(&shell));

        let mut sessions = self.write_sessions();
        if sessions.len() >= self.max_sessions {
            return Err(TerminalError::TooManySessions(self.max_sessions));
        }

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| TerminalError::Spawn(format!("openpty: {err}")))?;

        let mut cmd = CommandBuilder::new(&shell);
        cmd.args(&args);
        if let Some(cwd) = config.cwd.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
            cmd.cwd(PathBuf::from(cwd));
        }
        cmd.env("TERM", "xterm-256color");
        if let Some(extra) = &config.env {
            for (key, value) in extra {
                cmd.env(key, value);
            }
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|err| TerminalError::Spawn(format!("spawn {shell}: {err}")))?;
        let pid = child.process_id();
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|err| TerminalError::Spawn(format!("clone reader: {err}")))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|err| TerminalError::Spawn(format!("take writer: {err}")))?;
        drop(pair.slave);

        let id = self.next_id(&sessions);
        let info = TerminalInfo {
            id: id.clone(),
            title,
            shell: shell.clone(),
            cwd: config.cwd.clone(),
            created_at_ms: now_ms(),
            pid,
            cols,
            rows,
            status: TerminalStatus::Running,
            exit_code: None,
            bytes_out: 0,
            kind: TerminalKind::ConPty,
        };
        let (events, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let shared = Arc::new(SessionShared {
            id: id.clone(),
            info: Mutex::new(info.clone()),
            output: Mutex::new(OutputBuffer::new(OUTPUT_BUFFER_LIMIT)),
            events,
            backend: Backend::Pty(PtyBackend {
                master: Mutex::new(Some(pair.master)),
                writer: Mutex::new(Some(writer)),
                child: Mutex::new(child),
            }),
        });
        sessions.insert(id, Arc::clone(&shared));
        drop(sessions);

        let answer_dsr = config.headless.unwrap_or(true);
        spawn_reader(Arc::clone(&shared), reader, answer_dsr);
        spawn_waiter(shared);
        Ok(info)
    }

    /// Mirrors an existing console process (Windows Terminal tab, classic
    /// console, IDE terminal ...) through the console bridge. Calling again
    /// for a PID that is already mirrored returns the existing session.
    pub fn attach_external(&self, target_pid: u32) -> Result<TerminalInfo, TerminalError> {
        if target_pid == 0 {
            return Err(TerminalError::Spawn("invalid pid 0".to_string()));
        }
        let mut sessions = self.write_sessions();
        for existing in sessions.values() {
            if let Backend::External(external) = &existing.backend {
                if external.target_pid == target_pid {
                    let info = lock(&existing.info).clone();
                    return Ok(info);
                }
            }
        }
        if sessions.len() >= self.max_sessions {
            return Err(TerminalError::TooManySessions(self.max_sessions));
        }
        let name = termscope_sys::quick_process_table()
            .into_iter()
            .find(|row| row.pid == target_pid)
            .map(|row| row.name)
            .ok_or_else(|| TerminalError::NotFound(format!("pid {target_pid}")))?;

        let mut command = Command::new(&self.bridge_exe);
        command
            .arg("--console-bridge")
            .arg(target_pid.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command
            .spawn()
            .map_err(|err| TerminalError::Spawn(format!("console bridge: {err}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| TerminalError::Spawn("console bridge stdin unavailable".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| TerminalError::Spawn("console bridge stdout unavailable".to_string()))?;

        let id = self.next_id(&sessions);
        let info = TerminalInfo {
            id: id.clone(),
            title: format!("外部终端 · {name}"),
            shell: name,
            cwd: None,
            created_at_ms: now_ms(),
            pid: Some(target_pid),
            cols: DEFAULT_COLS,
            rows: DEFAULT_ROWS,
            status: TerminalStatus::Running,
            exit_code: None,
            bytes_out: 0,
            kind: TerminalKind::External,
        };
        let (events, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let shared = Arc::new(SessionShared {
            id: id.clone(),
            info: Mutex::new(info.clone()),
            output: Mutex::new(OutputBuffer::new(OUTPUT_BUFFER_LIMIT)),
            events,
            backend: Backend::External(ExternalBackend {
                target_pid,
                stdin: Mutex::new(Some(stdin)),
                bridge: Mutex::new(Some(child)),
            }),
        });
        sessions.insert(id, Arc::clone(&shared));
        drop(sessions);
        spawn_external_pump(shared, stdout);
        Ok(info)
    }

    /// Lists every known session (running and exited), oldest first.
    pub fn list(&self) -> Vec<TerminalInfo> {
        let mut list: Vec<TerminalInfo> = self
            .read_sessions()
            .values()
            .map(|shared| lock(&shared.info).clone())
            .collect();
        list.sort_by(|a, b| a.created_at_ms.cmp(&b.created_at_ms).then_with(|| a.id.cmp(&b.id)));
        list
    }

    pub fn info(&self, id: &str) -> Result<TerminalInfo, TerminalError> {
        let shared = self.get(id)?;
        let info = lock(&shared.info).clone();
        Ok(info)
    }

    /// Sends raw bytes (keystrokes or text, including `\r`) to the shell.
    pub fn write(&self, id: &str, data: &str) -> Result<(), TerminalError> {
        let shared = self.get(id)?;
        if lock(&shared.info).status == TerminalStatus::Exited {
            return Err(TerminalError::Exited(id.to_string()));
        }
        shared.write_input(data).map_err(TerminalError::Io)
    }

    /// Resizes the pseudo console; resizing an exited session is a no-op.
    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<TerminalInfo, TerminalError> {
        if !(MIN_COLS..=MAX_COLS).contains(&cols) || !(MIN_ROWS..=MAX_ROWS).contains(&rows) {
            return Err(TerminalError::InvalidSize { cols, rows });
        }
        let shared = self.get(id)?;
        let Some(pty) = shared.pty() else {
            // External terminals keep their own size; the mirrored frame
            // updates `cols`/`rows` whenever the real window is resized.
            return Ok(lock(&shared.info).clone());
        };
        if lock(&shared.info).status == TerminalStatus::Exited {
            return Ok(lock(&shared.info).clone());
        }
        let master_guard = lock(&pty.master);
        let Some(master) = master_guard.as_ref() else {
            return Ok(lock(&shared.info).clone());
        };
        master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| TerminalError::Io(err.to_string()))?;
        let mut info = lock(&shared.info);
        info.cols = cols;
        info.rows = rows;
        Ok(info.clone())
    }

    /// Reads buffered output starting at the byte offset `since_offset`.
    pub fn read_output(
        &self,
        id: &str,
        since_offset: u64,
        max_bytes: usize,
    ) -> Result<OutputSlice, TerminalError> {
        let shared = self.get(id)?;
        Ok(shared.read_output(since_offset, max_bytes))
    }

    pub fn subscribe(&self, id: &str) -> Result<broadcast::Receiver<SessionEvent>, TerminalError> {
        let shared = self.get(id)?;
        Ok(shared.events.subscribe())
    }

    /// Closes a session: kills the shell's process tree (children first),
    /// releases the pseudo console and forgets the session.
    pub fn close(&self, id: &str) -> Result<CloseOutcome, TerminalError> {
        let shared = self
            .write_sessions()
            .remove(id)
            .ok_or_else(|| TerminalError::NotFound(id.to_string()))?;

        let info = lock(&shared.info).clone();
        let mut killed = Vec::new();
        let mut failed = Vec::new();

        match &shared.backend {
            Backend::Pty(pty) => {
                if info.status == TerminalStatus::Running {
                    if let Some(root_pid) = info.pid {
                        let table = termscope_sys::quick_process_table();
                        let links: Vec<ProcessLink> = table
                            .iter()
                            .map(|row| ProcessLink {
                                pid: row.pid,
                                parent_pid: row.parent_pid,
                            })
                            .collect();
                        let mut targets: Vec<(u32, String, u64)> =
                            collect_descendant_pids(&links, root_pid)
                                .into_iter()
                                .filter_map(|child| table.iter().find(|row| row.pid == child))
                                .map(|row| (row.pid, row.name.clone(), row.start_time_secs))
                                .collect();
                        // BFS order reversed = deepest descendants first; the shell
                        // root goes last so nothing is respawned mid-cleanup.
                        targets.reverse();
                        if let Some(row) = table.iter().find(|row| row.pid == root_pid) {
                            targets.push((row.pid, row.name.clone(), row.start_time_secs));
                        }

                        for (pid, name, start_time_secs) in targets {
                            if pid == self.self_pid {
                                continue;
                            }
                            let critical = if pid == 0 || pid == 4 {
                                false
                            } else {
                                match termscope_sys::is_critical(pid) {
                                    Ok(flag) => flag,
                                    Err(SysError::NotFound(_)) => continue,
                                    Err(err) => {
                                        failed.push(format!("pid {pid} ({name}): {err}"));
                                        continue;
                                    }
                                }
                            };
                            if let Err(denied) =
                                self.policy.check_kill(pid, &name, critical, self.self_pid)
                            {
                                failed.push(format!(
                                    "pid {pid} ({name}): skipped ({})",
                                    denied.reason
                                ));
                                continue;
                            }
                            match termscope_sys::terminate_process(pid, Some(start_time_secs)) {
                                Ok(()) => killed.push(pid),
                                Err(SysError::NotFound(_)) => {}
                                Err(err) => failed.push(format!("pid {pid} ({name}): {err}")),
                            }
                        }
                    }
                }

                // Release the input and pseudo-console handles only after the tree is
                // gone: dropping the writer earlier could let the shell see EOF and
                // exit on its own before the tree walk runs.
                let writer = lock(&pty.writer).take();
                drop(writer);
                let master = lock(&pty.master).take();
                drop(master);
            }
            Backend::External(external) => {
                // Detach only: closing our stdin ends the bridge process while the
                // real external terminal and its shell stay untouched.
                let stdin = lock(&external.stdin).take();
                drop(stdin);
                if let Some(mut bridge) = lock(&external.bridge).take() {
                    let deadline = Instant::now() + Duration::from_millis(600);
                    loop {
                        match bridge.try_wait() {
                            Ok(Some(_)) => break,
                            _ => {
                                if Instant::now() >= deadline {
                                    let _ = bridge.kill();
                                    let _ = bridge.wait();
                                    break;
                                }
                                thread::sleep(Duration::from_millis(20));
                            }
                        }
                    }
                }
            }
        }

        tracing::info!(
            session = %id,
            killed = killed.len(),
            failed = failed.len(),
            "terminal session closed"
        );
        Ok(CloseOutcome {
            id: info.id,
            killed,
            failed,
            removed: true,
        })
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Picks the shell: explicit config, then `TERMSCOPE_SHELL`, then `%COMSPEC%`,
/// then `cmd.exe`.
fn resolve_shell(configured: Option<&str>) -> String {
    if let Some(shell) = configured.map(str::trim).filter(|s| !s.is_empty()) {
        return shell.to_string();
    }
    for key in ["TERMSCOPE_SHELL", "COMSPEC"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    "cmd.exe".to_string()
}

fn shell_file_name(shell: &str) -> String {
    let lower = shell.to_ascii_lowercase();
    lower
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(lower.as_str())
        .to_string()
}

fn resolve_args(shell: &str, configured: Option<Vec<String>>) -> Vec<String> {
    if let Some(args) = configured {
        return args;
    }
    match shell_file_name(shell).as_str() {
        "powershell.exe" | "pwsh.exe" | "pwsh" => vec!["-NoLogo".to_string()],
        _ => Vec::new(),
    }
}

fn default_title(shell: &str) -> String {
    let file = shell_file_name(shell);
    let stem = file.strip_suffix(".exe").unwrap_or(file.as_str());
    match stem {
        "cmd" => "Command Prompt".to_string(),
        "powershell" => "PowerShell".to_string(),
        "pwsh" => "PowerShell 7".to_string(),
        "bash" => "Bash".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn cmd_manager_and_id() -> (TerminalManager, String) {
        let manager = TerminalManager::new();
        let info = manager
            .create(TerminalConfig {
                shell: Some("cmd.exe".to_string()),
                ..TerminalConfig::default()
            })
            .expect("create cmd session");
        (manager, info.id)
    }

    fn wait_for_output(
        manager: &TerminalManager,
        id: &str,
        needle: &str,
        timeout: Duration,
    ) -> String {
        let mut collected: Vec<u8> = Vec::new();
        let mut cursor = 0u64;
        let deadline = Instant::now() + timeout;
        loop {
            let slice = manager
                .read_output(id, cursor, 64 * 1024)
                .expect("read terminal output");
            cursor = slice.next_offset;
            collected.extend_from_slice(&slice.data);
            let text = String::from_utf8_lossy(&collected).into_owned();
            if text.contains(needle) {
                return text;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {needle:?}; collected so far: {text:?}"
            );
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn wait_for_exit(manager: &TerminalManager, id: &str, timeout: Duration) -> TerminalInfo {
        let deadline = Instant::now() + timeout;
        loop {
            let info = manager.info(id).expect("session info");
            if info.status == TerminalStatus::Exited {
                return info;
            }
            assert!(Instant::now() < deadline, "timed out waiting for exit");
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    #[test]
    fn shell_defaults_are_resolved() {
        assert_eq!(resolve_shell(Some("  ")), resolve_shell(None));
        assert_eq!(default_title("C:\\Windows\\System32\\cmd.exe"), "Command Prompt");
        assert_eq!(default_title("powershell.exe"), "PowerShell");
        assert_eq!(default_title("pwsh"), "PowerShell 7");
        assert_eq!(default_title("C:/tools/fish.exe"), "fish");
        assert_eq!(
            resolve_args("C:\\Program Files\\PowerShell\\7\\pwsh.exe", None),
            vec!["-NoLogo".to_string()]
        );
        assert!(resolve_args("cmd.exe", None).is_empty());
        assert_eq!(
            resolve_args("cmd.exe", Some(vec!["/k".to_string()])),
            vec!["/k".to_string()]
        );
    }

    #[test]
    fn session_runs_commands_and_reports_output() {
        let (manager, id) = cmd_manager_and_id();
        let info = manager.info(&id).expect("session info");
        assert_eq!(info.status, TerminalStatus::Running);
        assert!(info.pid.is_some());
        assert_eq!(info.cols, DEFAULT_COLS);

        manager
            .write(&id, "echo hello-termscope\r\n")
            .expect("write command");
        let text = wait_for_output(&manager, &id, "hello-termscope", Duration::from_secs(10));
        assert!(text.contains("hello-termscope"));

        // Re-reading from the end of the buffer yields nothing new.
        let all = manager
            .read_output(&id, 0, 256 * 1024)
            .expect("read all output");
        let end = all.total_written;
        let empty = manager
            .read_output(&id, end, 1024)
            .expect("read at end");
        assert!(empty.data.is_empty());
        assert_eq!(empty.next_offset, end);

        let resized = manager.resize(&id, 100, 40).expect("resize");
        assert_eq!((resized.cols, resized.rows), (100, 40));
        assert!(manager.resize(&id, 1, 1).is_err());

        assert!(manager.list().iter().any(|entry| entry.id == id));

        let outcome = manager.close(&id).expect("close");
        assert!(outcome.removed);
        assert!(matches!(manager.info(&id), Err(TerminalError::NotFound(_))));
    }

    #[test]
    fn one_shot_process_exits_with_status() {
        let manager = TerminalManager::new();
        let info = manager
            .create(TerminalConfig {
                shell: Some("cmd.exe".to_string()),
                args: Some(vec!["/c".to_string(), "echo bye-from-termscope".to_string()]),
                title: Some("One Shot".to_string()),
                ..TerminalConfig::default()
            })
            .expect("create one-shot session");
        assert_eq!(info.title, "One Shot");

        let text = wait_for_output(&manager, &info.id, "bye-from-termscope", Duration::from_secs(10));
        assert!(text.contains("bye-from-termscope"));

        let exited = wait_for_exit(&manager, &info.id, Duration::from_secs(10));
        assert_eq!(exited.exit_code, Some(0));
        assert!(matches!(
            manager.write(&info.id, "x"),
            Err(TerminalError::Exited(_))
        ));

        // Closing an exited session simply forgets it and kills nothing.
        let outcome = manager.close(&info.id).expect("close exited");
        assert!(outcome.removed);
        assert!(outcome.killed.is_empty());
    }

    #[test]
    fn closing_session_kills_shell_tree() {
        let (manager, id) = cmd_manager_and_id();
        let pid = manager
            .info(&id)
            .expect("session info")
            .pid
            .expect("shell pid");
        manager
            .write(&id, "ping -n 60 127.0.0.1 > nul\r\n")
            .expect("start long running command");

        // Wait until the shell has spawned a child (ping.exe).
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let table = termscope_sys::quick_process_table();
            let links: Vec<ProcessLink> = table
                .iter()
                .map(|row| ProcessLink {
                    pid: row.pid,
                    parent_pid: row.parent_pid,
                })
                .collect();
            if !collect_descendant_pids(&links, pid).is_empty() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "ping child never appeared under shell pid {pid}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }

        let outcome = manager.close(&id).expect("close running session");
        assert!(
            outcome.killed.contains(&pid),
            "shell pid {pid} should have been killed: {outcome:?}"
        );
        assert!(outcome.killed.len() >= 2, "child tree should be killed: {outcome:?}");

        // The shell process must disappear from the OS process table.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let alive = termscope_sys::quick_process_table()
                .iter()
                .any(|row| row.pid == pid);
            if !alive {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "shell pid {pid} still alive after close"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn unknown_session_and_limits_are_reported() {
        let manager = TerminalManager::with_max_sessions(1);
        assert!(matches!(
            manager.info("missing"),
            Err(TerminalError::NotFound(_))
        ));
        assert!(matches!(
            manager.write("missing", "x"),
            Err(TerminalError::NotFound(_))
        ));
        assert!(matches!(
            manager.resize("missing", 80, 24),
            Err(TerminalError::NotFound(_))
        ));
        assert!(matches!(
            manager.close("missing"),
            Err(TerminalError::NotFound(_))
        ));

        let first = manager
            .create(TerminalConfig::default())
            .expect("first session");
        let second = manager.create(TerminalConfig::default());
        assert!(matches!(second, Err(TerminalError::TooManySessions(1))));
        manager.close(&first.id).expect("close first");
    }
}
