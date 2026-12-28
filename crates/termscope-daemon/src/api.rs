//! Local HTTP + WebSocket API for TermScope.
//!
//! Security model (v0.1):
//! - Binds to loopback only (the CLI hard-codes `127.0.0.1`).
//! - Every route except `/api/health` requires a bearer token, supplied via
//!   `Authorization: Bearer <token>`, `X-TermScope-Token: <token>`, or (for
//!   browsers opening a WebSocket) `?token=<token>`.
//! - Every termination/trim request is vetted by [`SafetyPolicy`] plus the OS
//!   `IsProcessCritical` flag and a PID-identity check before touching a process.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::json;
use termscope_core::{
    collect_descendants, find_external_shells, sort_processes, ExternalTerminal, HistoryRing,
    HistorySample, KillDenyReason, KillDenied, ProcessInfo, ProcessSort, SafetyPolicy, Snapshot,
};
use termscope_sys::SysError;
use termscope_terminal::{
    CloseOutcome, SessionEvent, TerminalConfig, TerminalError, TerminalInfo, TerminalKind,
    TerminalManager, TerminalStatus,
};
use tokio::sync::watch;
use tower_http::cors::CorsLayer;

use crate::collector::CollectorHandle;
use crate::workspaces::{WorkspaceInput, WorkspaceProfile, WorkspaceStore};

#[derive(Clone)]
pub struct AppState {
    inner: Arc<AppStateInner>,
}

struct AppStateInner {
    token: String,
    self_pid: u32,
    policy: SafetyPolicy,
    snapshots: watch::Receiver<Option<Arc<Snapshot>>>,
    history: Arc<Mutex<HistoryRing>>,
    terminals: Arc<TerminalManager>,
    workspaces: Arc<WorkspaceStore>,
    started_at: Instant,
    interval_ms: u64,
    elevated: bool,
    version: &'static str,
}

impl AppState {
    /// Builds the state from a running collector, with a fresh terminal
    /// manager. The listener always owns its own `self_pid` + `SafetyPolicy`
    /// so it can never be tricked into terminating itself or a protected
    /// process.
    pub fn new(token: impl Into<String>, collector: &CollectorHandle, interval_ms: u64) -> Self {
        Self::with_terminals(
            token,
            collector,
            interval_ms,
            Arc::new(TerminalManager::new()),
        )
    }

    /// Like [`AppState::new`], but shares a pre-existing terminal manager with
    /// the caller (used by the desktop shell so its window and the local API
    /// see the same sessions).
    pub fn with_terminals(
        token: impl Into<String>,
        collector: &CollectorHandle,
        interval_ms: u64,
        terminals: Arc<TerminalManager>,
    ) -> Self {
        Self {
            inner: Arc::new(AppStateInner {
                token: token.into(),
                self_pid: termscope_sys::current_pid(),
                policy: SafetyPolicy::windows_default(),
                snapshots: collector.subscribe(),
                history: collector.history_store(),
                terminals,
                workspaces: Arc::new(WorkspaceStore::load(WorkspaceStore::default_path())),
                started_at: Instant::now(),
                interval_ms,
                elevated: termscope_sys::is_elevated(),
                version: env!("CARGO_PKG_VERSION"),
            }),
        }
    }

    /// Shared terminal session manager.
    pub fn terminals(&self) -> Arc<TerminalManager> {
        Arc::clone(&self.inner.terminals)
    }

    pub fn workspaces(&self) -> Arc<WorkspaceStore> {
        Arc::clone(&self.inner.workspaces)
    }

    pub fn token(&self) -> &str {
        &self.inner.token
    }

    pub fn self_pid(&self) -> u32 {
        self.inner.self_pid
    }

    fn elevated(&self) -> bool {
        self.inner.elevated
    }

    fn interval_ms(&self) -> u64 {
        self.inner.interval_ms
    }

    fn version(&self) -> &'static str {
        self.inner.version
    }

    fn policy(&self) -> &SafetyPolicy {
        &self.inner.policy
    }

    fn subscribe(&self) -> watch::Receiver<Option<Arc<Snapshot>>> {
        self.inner.snapshots.clone()
    }

    fn latest(&self) -> Option<Arc<Snapshot>> {
        self.inner.snapshots.borrow().as_ref().cloned()
    }

    fn history(&self) -> Vec<HistorySample> {
        self.inner
            .history
            .lock()
            .map(|ring| ring.to_vec())
            .unwrap_or_default()
    }

    async fn current_snapshot(&self) -> Result<Arc<Snapshot>, ApiError> {
        if let Some(snapshot) = self.latest() {
            return Ok(snapshot);
        }
        let mut rx = self.subscribe();
        let result = tokio::time::timeout(Duration::from_secs(10), rx.wait_for(|v| v.is_some())).await;
        match result {
            Ok(Ok(guard)) => guard
                .as_ref()
                .cloned()
                .ok_or_else(|| ApiError::Internal("snapshot channel closed".to_string())),
            Ok(Err(_)) => Err(ApiError::Internal("collector stopped".to_string())),
            Err(_) => Err(ApiError::Internal(
                "timed out waiting for the first snapshot".to_string(),
            )),
        }
    }
}

/// Error envelope: `{"error": {"code": "...", "message": "..."}}`.
#[derive(Debug)]
enum ApiError {
    Unauthorized,
    BadRequest(String),
    NotFound(String),
    KillDenied(KillDenied),
    Sys(SysError),
    Terminal(TerminalError),
    Internal(String),
}

impl From<SysError> for ApiError {
    fn from(err: SysError) -> Self {
        Self::Sys(err)
    }
}

impl From<TerminalError> for ApiError {
    fn from(err: TerminalError) -> Self {
        Self::Terminal(err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::KillDenied(denied) => {
                let body = json!({
                    "error": {
                        "code": "kill_denied",
                        "message": denied.to_string(),
                        "reason": denied.reason,
                        "pid": denied.pid,
                    }
                });
                (StatusCode::FORBIDDEN, Json(body)).into_response()
            }
            other => {
                let (status, code, message) = match other {
                    Self::Unauthorized => (
                        StatusCode::UNAUTHORIZED,
                        "unauthorized",
                        "missing or invalid bearer token".to_string(),
                    ),
                    Self::BadRequest(message) => (StatusCode::BAD_REQUEST, "bad_request", message),
                    Self::NotFound(message) => (StatusCode::NOT_FOUND, "not_found", message),
                    Self::Internal(message) => {
                        (StatusCode::INTERNAL_SERVER_ERROR, "internal", message)
                    }
                    Self::Sys(err) => {
                        let status = match &err {
                            SysError::NotFound(_) => StatusCode::NOT_FOUND,
                            SysError::AccessDenied(_) => StatusCode::FORBIDDEN,
                            SysError::IdentityMismatch { .. } => StatusCode::CONFLICT,
                            SysError::Windows { .. } => StatusCode::INTERNAL_SERVER_ERROR,
                        };
                        let code = match &err {
                            SysError::NotFound(_) => "not_found",
                            SysError::AccessDenied(_) => "access_denied",
                            SysError::IdentityMismatch { .. } => "identity_mismatch",
                            SysError::Windows { .. } => "windows_error",
                        };
                        (status, code, err.to_string())
                    }
                    Self::Terminal(err) => {
                        let (status, code) = match &err {
                            TerminalError::NotFound(_) => (StatusCode::NOT_FOUND, "terminal_not_found"),
                            TerminalError::TooManySessions(_) => {
                                (StatusCode::CONFLICT, "too_many_sessions")
                            }
                            TerminalError::InvalidSize { .. } => {
                                (StatusCode::BAD_REQUEST, "invalid_size")
                            }
                            TerminalError::Exited(_) => (StatusCode::CONFLICT, "terminal_exited"),
                            TerminalError::Spawn(_) | TerminalError::Io(_) => {
                                (StatusCode::INTERNAL_SERVER_ERROR, "terminal_error")
                            }
                        };
                        (status, code, err.to_string())
                    }
                    Self::KillDenied(_) => unreachable!("handled above"),
                };
                let body = json!({ "error": { "code": code, "message": message } });
                (status, Json(body)).into_response()
            }
        }
    }
}

#[derive(Serialize)]
struct HealthResponse {
    name: &'static str,
    version: &'static str,
    pid: u32,
    elevated: bool,
    interval_ms: u64,
    uptime_secs: u64,
    seq: u64,
    process_count: usize,
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    let (seq, process_count) = state
        .latest()
        .map(|snapshot| (snapshot.seq, snapshot.system.process_count))
        .unwrap_or((0, 0));
    Json(HealthResponse {
        name: "termscope",
        version: state.version(),
        pid: state.self_pid(),
        elevated: state.elevated(),
        interval_ms: state.interval_ms(),
        uptime_secs: state.inner.started_at.elapsed().as_secs(),
        seq,
        process_count,
    })
}

async fn snapshot(State(state): State<AppState>) -> Result<Json<Arc<Snapshot>>, ApiError> {
    Ok(Json(state.current_snapshot().await?))
}

#[derive(Debug, Default, Deserialize)]
struct ProcessQuery {
    sort: Option<String>,
    limit: Option<usize>,
    filter: Option<String>,
}

#[derive(Serialize)]
struct ProcessesResponse {
    seq: u64,
    taken_at_ms: u64,
    /// Processes matching the filter before `limit` was applied.
    total: usize,
    /// Processes in `processes`.
    count: usize,
    processes: Vec<ProcessInfo>,
}

fn filter_processes(processes: &[ProcessInfo], filter: Option<&str>) -> Vec<ProcessInfo> {
    let needle = filter
        .map(|raw| raw.trim().to_ascii_lowercase())
        .filter(|raw| !raw.is_empty());
    processes
        .iter()
        .filter(|p| match &needle {
            None => true,
            Some(needle) => {
                p.name.to_ascii_lowercase().contains(needle) || p.pid.to_string() == *needle
            }
        })
        .cloned()
        .collect()
}

async fn processes(
    State(state): State<AppState>,
    Query(query): Query<ProcessQuery>,
) -> Result<Json<ProcessesResponse>, ApiError> {
    let sort = match query.sort.as_deref() {
        None => ProcessSort::Cpu,
        Some(raw) => ProcessSort::parse(raw).ok_or_else(|| {
            ApiError::BadRequest(format!(
                "unknown sort '{raw}' (expected cpu, mem, pid or name)"
            ))
        })?,
    };
    let snapshot = state.current_snapshot().await?;
    let mut list = filter_processes(&snapshot.processes, query.filter.as_deref());
    let total = list.len();
    sort_processes(&mut list, sort);
    if let Some(limit) = query.limit {
        list.truncate(limit);
    }
    let count = list.len();
    Ok(Json(ProcessesResponse {
        seq: snapshot.seq,
        taken_at_ms: snapshot.taken_at_ms,
        total,
        count,
        processes: list,
    }))
}

async fn history(State(state): State<AppState>) -> Json<Vec<HistorySample>> {
    Json(state.history())
}

#[derive(Debug, Default, Deserialize)]
struct KillRequest {
    #[serde(default)]
    tree: bool,
}

#[derive(Serialize)]
struct TargetFailure {
    pid: u32,
    name: String,
    error: String,
}

#[derive(Serialize)]
struct TargetSkipped {
    pid: u32,
    name: String,
    reason: KillDenyReason,
}

#[derive(Serialize)]
struct KillResponse {
    root_pid: u32,
    tree: bool,
    killed: Vec<u32>,
    failed: Vec<TargetFailure>,
    skipped: Vec<TargetSkipped>,
}

/// Runs the safety checks for one target. `Ok(None)` means the process is
/// already gone and can be silently skipped.
fn assess_target(
    state: &AppState,
    info: &ProcessInfo,
) -> Result<Result<(), KillDenied>, SysError> {
    let self_pid = state.self_pid();
    let critical = if info.pid == 0 || info.pid == 4 || info.pid == self_pid {
        false
    } else {
        termscope_sys::is_critical(info.pid)?
    };
    Ok(state
        .policy()
        .check_kill(info.pid, &info.name, critical, self_pid))
}

async fn kill(
    Path(pid): Path<u32>,
    State(state): State<AppState>,
    Json(body): Json<KillRequest>,
) -> Result<Json<KillResponse>, ApiError> {
    let snapshot = state.current_snapshot().await?;
    let root = snapshot
        .find(pid)
        .cloned()
        .ok_or_else(|| ApiError::NotFound(format!("pid {pid} is not in the latest snapshot")))?;

    let mut targets: Vec<ProcessInfo> = vec![root];
    if body.tree {
        for child_pid in collect_descendants(&snapshot.processes, pid) {
            if let Some(info) = snapshot.find(child_pid) {
                targets.push(info.clone());
            }
        }
    }

    // Vet every target before killing anything: an all-or-nothing policy pass
    // for the root, with protected descendants skipped and reported.
    let mut allowed: Vec<&ProcessInfo> = Vec::with_capacity(targets.len());
    let mut skipped: Vec<TargetSkipped> = Vec::new();
    for info in &targets {
        match assess_target(&state, info) {
            Ok(Ok(())) => allowed.push(info),
            Ok(Err(denied)) => {
                if info.pid == pid {
                    return Err(ApiError::KillDenied(denied));
                }
                skipped.push(TargetSkipped {
                    pid: info.pid,
                    name: info.name.clone(),
                    reason: denied.reason,
                });
            }
            Err(SysError::NotFound(_)) => {}
            Err(SysError::AccessDenied(_)) => {
                let denied = KillDenied {
                    pid: info.pid,
                    name: info.name.clone(),
                    reason: KillDenyReason::NotAccessible,
                };
                if info.pid == pid {
                    return Err(ApiError::KillDenied(denied));
                }
                skipped.push(TargetSkipped {
                    pid: info.pid,
                    name: info.name.clone(),
                    reason: denied.reason,
                });
            }
            Err(other) => return Err(ApiError::Sys(other)),
        }
    }

    // Kill children before parents so nothing gets re-spawned or orphaned.
    let mut killed = Vec::new();
    let mut failed = Vec::new();
    for info in allowed.iter().rev() {
        match termscope_sys::terminate_process(info.pid, Some(info.start_time_secs)) {
            Ok(()) => killed.push(info.pid),
            Err(err) => failed.push(TargetFailure {
                pid: info.pid,
                name: info.name.clone(),
                error: err.to_string(),
            }),
        }
    }

    Ok(Json(KillResponse {
        root_pid: pid,
        tree: body.tree,
        killed,
        failed,
        skipped,
    }))
}

#[derive(Serialize)]
struct TrimResponse {
    pid: u32,
    name: String,
    before_bytes: u64,
    after_bytes: u64,
    freed_bytes: u64,
}

async fn trim(
    Path(pid): Path<u32>,
    State(state): State<AppState>,
) -> Result<Json<TrimResponse>, ApiError> {
    let snapshot = state.current_snapshot().await?;
    let info = snapshot
        .find(pid)
        .cloned()
        .ok_or_else(|| ApiError::NotFound(format!("pid {pid} is not in the latest snapshot")))?;

    match assess_target(&state, &info) {
        Ok(Ok(())) => {}
        Ok(Err(denied)) => return Err(ApiError::KillDenied(denied)),
        Err(SysError::AccessDenied(_)) => {
            return Err(ApiError::KillDenied(KillDenied {
                pid: info.pid,
                name: info.name,
                reason: KillDenyReason::NotAccessible,
            }))
        }
        Err(other) => return Err(ApiError::Sys(other)),
    }

    let result = termscope_sys::trim_working_set(pid)?;
    Ok(Json(TrimResponse {
        pid,
        name: info.name,
        before_bytes: result.before_bytes,
        after_bytes: result.after_bytes,
        freed_bytes: result.before_bytes.saturating_sub(result.after_bytes),
    }))
}

fn encode_base64(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

#[derive(Serialize)]
struct TerminalsResponse {
    terminals: Vec<TerminalInfo>,
    /// Interactive shells running elsewhere on the machine that TermScope can
    /// mirror (`POST /api/terminals/attach`).
    external: Vec<ExternalTerminal>,
}

fn excluded_external_roots(terminals: &[TerminalInfo]) -> Vec<u32> {
    terminals
        .iter()
        .filter_map(|terminal| match terminal.kind {
            TerminalKind::ConPty => (terminal.status == TerminalStatus::Running)
                .then_some(terminal.pid)
                .flatten(),
            TerminalKind::External => terminal.pid,
        })
        .collect()
}

async fn list_terminals(State(state): State<AppState>) -> Json<TerminalsResponse> {
    let terminals = state.terminals().list();
    let excluded = excluded_external_roots(&terminals);
    let external = match state.latest() {
        Some(snapshot) => find_external_shells(&snapshot.processes, &excluded),
        None => Vec::new(),
    };
    Json(TerminalsResponse {
        terminals,
        external,
    })
}

async fn create_terminal(
    State(state): State<AppState>,
    Json(config): Json<TerminalConfig>,
) -> Result<Json<TerminalInfo>, ApiError> {
    let info = state.terminals().create(config)?;
    Ok(Json(info))
}

async fn get_terminal(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<TerminalInfo>, ApiError> {
    Ok(Json(state.terminals().info(&id)?))
}

#[derive(Deserialize)]
struct TerminalAttachRequest {
    pid: u32,
}

async fn attach_terminal(
    State(state): State<AppState>,
    Json(body): Json<TerminalAttachRequest>,
) -> Result<Json<TerminalInfo>, ApiError> {
    let info = state.terminals().attach_external(body.pid)?;
    Ok(Json(info))
}

async fn delete_terminal(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<CloseOutcome>, ApiError> {
    Ok(Json(state.terminals().close(&id)?))
}

#[derive(Deserialize)]
struct TerminalInputRequest {
    data: String,
}

async fn terminal_input(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(body): Json<TerminalInputRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state.terminals().write(&id, &body.data)?;
    Ok(Json(json!({ "ok": true, "id": id })))
}

#[derive(Deserialize)]
struct TerminalBroadcastRequest {
    #[serde(default)]
    ids: Vec<String>,
    data: String,
}

#[derive(Serialize)]
struct TerminalBroadcastResponse {
    delivered: Vec<String>,
    failed: Vec<serde_json::Value>,
}

async fn broadcast_terminal_input(
    State(state): State<AppState>,
    Json(body): Json<TerminalBroadcastRequest>,
) -> Result<Json<TerminalBroadcastResponse>, ApiError> {
    if body.data.is_empty() || body.data.len() > 16 * 1024 || body.data.contains('\0') {
        return Err(ApiError::BadRequest("广播输入长度需为 1–16384 字节且不含 NUL".to_string()));
    }
    let ids: Vec<String> = if body.ids.is_empty() {
        state
            .terminals()
            .list()
            .into_iter()
            .filter(|t| t.status == TerminalStatus::Running)
            .map(|t| t.id)
            .collect()
    } else {
        body.ids.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
    };
    if ids.len() > 64 {
        return Err(ApiError::BadRequest("单次广播最多 64 个会话".to_string()));
    }
    let mut delivered = Vec::new();
    let mut failed = Vec::new();
    for id in ids {
        match state.terminals().write(&id, &body.data) {
            Ok(()) => delivered.push(id),
            Err(err) => failed.push(json!({ "id": id, "error": err.to_string() })),
        }
    }
    Ok(Json(TerminalBroadcastResponse { delivered, failed }))
}

async fn list_workspaces(State(state): State<AppState>) -> Json<Vec<WorkspaceProfile>> {
    Json(state.workspaces().list())
}

async fn create_workspace(
    State(state): State<AppState>,
    Json(input): Json<WorkspaceInput>,
) -> Result<Json<WorkspaceProfile>, ApiError> {
    let profile = state.workspaces().create(input).map_err(ApiError::BadRequest)?;
    Ok(Json(profile))
}

async fn update_workspace(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(input): Json<WorkspaceInput>,
) -> Result<Json<WorkspaceProfile>, ApiError> {
    state
        .workspaces()
        .update(&id, input)
        .map_err(ApiError::BadRequest)?
        .map(Json)
        .ok_or_else(|| ApiError::NotFound(format!("工作区 {id} 不存在")))
}

async fn delete_workspace(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let removed = state.workspaces().delete(&id).map_err(ApiError::BadRequest)?;
    if !removed {
        return Err(ApiError::NotFound(format!("工作区 {id} 不存在")));
    }
    Ok(Json(json!({ "removed": true, "id": id })))
}

#[derive(Serialize)]
struct WorkspaceLaunchFailure {
    title: String,
    error: String,
}

#[derive(Serialize)]
struct WorkspaceLaunchResponse {
    profile_id: String,
    created: Vec<TerminalInfo>,
    failed: Vec<WorkspaceLaunchFailure>,
}

async fn launch_workspace(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<WorkspaceLaunchResponse>, ApiError> {
    let profile = state
        .workspaces()
        .get(&id)
        .ok_or_else(|| ApiError::NotFound(format!("工作区 {id} 不存在")))?;
    let mut created = Vec::new();
    let mut failed = Vec::new();
    for spec in &profile.sessions {
        let config = TerminalConfig {
            shell: spec.shell.clone(),
            args: spec.args.clone(),
            cwd: spec.cwd.clone(),
            title: spec.title.clone(),
            cols: Some(120),
            rows: Some(32),
            env: None,
            headless: Some(false),
        };
        match state.terminals().create(config) {
            Ok(info) => {
                if let Some(command) = spec.command.clone().filter(|c| !c.trim().is_empty()) {
                    let manager = Arc::clone(&state.terminals());
                    let session_id = info.id.clone();
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(1200));
                        let line = format!("{}\r", command.trim_end_matches(['\r', '\n']));
                        let _ = manager.write(&session_id, &line);
                    });
                }
                created.push(info);
            }
            Err(err) => failed.push(WorkspaceLaunchFailure {
                title: spec.title.clone().unwrap_or_else(|| "未命名会话".to_string()),
                error: err.to_string(),
            }),
        }
    }
    Ok(Json(WorkspaceLaunchResponse {
        profile_id: profile.id,
        created,
        failed,
    }))
}

#[derive(Deserialize)]
struct TerminalResizeRequest {
    cols: u16,
    rows: u16,
}

async fn terminal_resize(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(body): Json<TerminalResizeRequest>,
) -> Result<Json<TerminalInfo>, ApiError> {
    Ok(Json(
        state
            .terminals()
            .resize(&id, body.cols, body.rows)?,
    ))
}

#[derive(Debug, Default, Deserialize)]
struct TerminalOutputQuery {
    since: Option<u64>,
    max_bytes: Option<usize>,
}

#[derive(Serialize)]
struct TerminalOutputResponse {
    id: String,
    status: TerminalStatus,
    exit_code: Option<u32>,
    start_offset: u64,
    next_offset: u64,
    total_written: u64,
    oldest_offset: u64,
    truncated: bool,
    data_base64: String,
    /// UTF-8 lossy decoding of `data_base64` for text-oriented agents.
    text: String,
}

async fn terminal_output(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Query(query): Query<TerminalOutputQuery>,
) -> Result<Json<TerminalOutputResponse>, ApiError> {
    let manager = state.terminals();
    let info = manager.info(&id)?;
    let slice = manager.read_output(
        &id,
        query.since.unwrap_or(0),
        query.max_bytes.unwrap_or(64 * 1024),
    )?;
    let text = String::from_utf8_lossy(&slice.data).into_owned();
    Ok(Json(TerminalOutputResponse {
        id: info.id,
        status: info.status,
        exit_code: info.exit_code,
        start_offset: slice.start_offset,
        next_offset: slice.next_offset,
        total_written: slice.total_written,
        oldest_offset: slice.oldest_offset,
        truncated: slice.truncated,
        data_base64: encode_base64(&slice.data),
        text,
    }))
}

async fn terminal_stream(
    Path(id): Path<String>,
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
) -> Result<Response, ApiError> {
    let manager = state.terminals();
    let initial = manager.info(&id)?;
    let _ = manager.subscribe(&id)?;
    Ok(ws.on_upgrade(move |socket| terminal_stream_socket(socket, manager, id, initial)))
}

async fn send_ws_json(socket: &mut WebSocket, value: serde_json::Value) -> bool {
    match serde_json::to_string(&value) {
        Ok(payload) => socket.send(Message::Text(payload.into())).await.is_ok(),
        Err(_) => false,
    }
}

/// Streams a session over WebSocket: an `info` frame, the buffered backlog,
/// live output frames and finally an `exit` frame. Output frames carry
/// base64-encoded raw bytes plus cumulative byte offsets.
async fn terminal_stream_socket(
    mut socket: WebSocket,
    manager: Arc<TerminalManager>,
    id: String,
    initial: TerminalInfo,
) {
    if !send_ws_json(&mut socket, json!({ "type": "info", "info": initial })).await {
        return;
    }
    let mut events = match manager.subscribe(&id) {
        Ok(receiver) => receiver,
        Err(_) => return,
    };
    const CHUNK: usize = 256 * 1024;
    let mut cursor = 0u64;
    let mut synced = false;
    let mut ticker = tokio::time::interval(Duration::from_secs(5));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await;
    loop {
        // Drain everything currently buffered from `cursor`.
        loop {
            let slice = match manager.read_output(&id, cursor, CHUNK) {
                Ok(slice) => slice,
                Err(_) => return,
            };
            if slice.data.is_empty() {
                break;
            }
            cursor = slice.next_offset;
            let message = json!({
                "type": "output",
                "start_offset": slice.start_offset,
                "end_offset": slice.next_offset,
                "truncated": slice.truncated,
                "data_base64": encode_base64(&slice.data),
            });
            if !send_ws_json(&mut socket, message).await {
                return;
            }
            if slice.data.len() < CHUNK {
                break;
            }
        }
        if !synced {
            // Marks the end of the replay backlog; frames after this are live.
            if !send_ws_json(&mut socket, json!({ "type": "synced", "cursor": cursor })).await {
                return;
            }
            synced = true;
        }
        match manager.info(&id) {
            Ok(info) if info.status == TerminalStatus::Exited => {
                let _ =
                    send_ws_json(&mut socket, json!({ "type": "exit", "exit_code": info.exit_code }))
                        .await;
                return;
            }
            Ok(_) => {}
            Err(_) => return,
        }
        tokio::select! {
            event = events.recv() => {
                match event {
                    Ok(SessionEvent::Output { .. }) | Ok(SessionEvent::Exit { .. }) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        let _ = send_ws_json(&mut socket, json!({ "type": "exit", "exit_code": null })).await;
                        return;
                    }
                }
            }
            _ = ticker.tick() => {
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                    return;
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        handle_terminal_ws_message(&manager, &id, &text);
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

/// Handles client → server frames on `/api/terminals/{id}/stream`:
/// `{"type":"input","data":"..."}` and `{"type":"resize","cols":N,"rows":N}`.
fn handle_terminal_ws_message(manager: &TerminalManager, id: &str, text: &str) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    match value.get("type").and_then(|v| v.as_str()) {
        Some("input") => {
            if let Some(data) = value.get("data").and_then(|v| v.as_str()) {
                if let Err(err) = manager.write(id, data) {
                    tracing::debug!(session = id, "ws input failed: {err}");
                }
            }
        }
        Some("resize") => {
            if let (Some(cols), Some(rows)) = (
                value.get("cols").and_then(|v| v.as_u64()),
                value.get("rows").and_then(|v| v.as_u64()),
            ) {
                if let Err(err) = manager.resize(id, cols.clamp(1, u16::MAX as u64) as u16, rows.clamp(1, u16::MAX as u64) as u16) {
                    tracing::debug!(session = id, "ws resize failed: {err}");
                }
            }
        }
        _ => {}
    }
}

async fn stream(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| stream_snapshots(socket, state))
}

async fn stream_snapshots(mut socket: WebSocket, state: AppState) {
    let mut rx = state.subscribe();
    if rx.wait_for(|value| value.is_some()).await.is_err() {
        return;
    }
    loop {
        let snapshot = { rx.borrow_and_update().as_ref().cloned() };
        if let Some(snapshot) = snapshot {
            let Ok(payload) = serde_json::to_string(&*snapshot) else {
                break;
            };
            if socket.send(Message::Text(payload.into())).await.is_err() {
                break;
            }
        }
        tokio::select! {
            changed = rx.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

/// Compares the expected token and a candidate in constant time (for equal
/// lengths) so token verification does not leak a prefix match.
fn tokens_match(expected: &str, candidate: &str) -> bool {
    let a = expected.as_bytes();
    let b = candidate.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn header_token(headers: &HeaderMap) -> Option<String> {
    if let Some(value) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(rest) = value
            .strip_prefix("Bearer ")
            .or_else(|| value.strip_prefix("bearer "))
        {
            return Some(rest.trim().to_string());
        }
    }
    headers
        .get("x-termscope-token")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().to_string())
}

fn query_token(uri: &Uri) -> Option<String> {
    uri.query()?.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == "token").then(|| value.to_string())
    })
}

async fn require_auth(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let candidate = header_token(request.headers()).or_else(|| query_token(request.uri()));
    match candidate {
        Some(token) if tokens_match(state.token(), &token) => next.run(request).await,
        _ => ApiError::Unauthorized.into_response(),
    }
}

/// Builds the complete API router.
pub fn router(state: AppState) -> Router {
    let protected = Router::new()
        .route("/api/snapshot", get(snapshot))
        .route("/api/processes", get(processes))
        .route("/api/history", get(history))
        .route("/api/processes/{pid}/kill", post(kill))
        .route("/api/processes/{pid}/trim", post(trim))
        .route(
            "/api/terminals",
            get(list_terminals).post(create_terminal),
        )
        .route("/api/terminals/attach", post(attach_terminal))
        .route("/api/terminals/broadcast", post(broadcast_terminal_input))
        .route("/api/terminals/{id}", get(get_terminal).delete(delete_terminal))
        .route("/api/terminals/{id}/input", post(terminal_input))
        .route("/api/terminals/{id}/resize", post(terminal_resize))
        .route("/api/terminals/{id}/output", get(terminal_output))
        .route("/api/terminals/{id}/stream", get(terminal_stream))
        .route("/api/workspaces", get(list_workspaces).post(create_workspace))
        .route(
            "/api/workspaces/{id}",
            axum::routing::put(update_workspace).delete(delete_workspace),
        )
        .route("/api/workspaces/{id}/launch", post(launch_workspace))
        .route("/api/stream", get(stream))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth));

    Router::new()
        .route("/api/health", get(health))
        .merge(protected)
        .with_state(state)
        // The desktop webview and the Vite dev server call this loopback API
        // cross-origin; the bearer token remains the security boundary.
        .layer(CorsLayer::permissive())
}

/// Serves the API on an already-bound listener until `shutdown` resolves.
pub async fn serve(
    listener: tokio::net::TcpListener,
    state: AppState,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_comparison_requires_exact_match() {
        assert!(tokens_match("abc123", "abc123"));
        assert!(!tokens_match("abc123", "abc124"));
        assert!(!tokens_match("abc123", "abc12"));
        assert!(!tokens_match("abc123", ""));
        assert!(tokens_match("", ""));
    }

    #[test]
    fn header_and_query_token_extraction() {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, "Bearer secret".parse().expect("valid"));
        assert_eq!(header_token(&headers), Some("secret".to_string()));

        let mut headers = HeaderMap::new();
        headers.insert("x-termscope-token", "other".parse().expect("valid"));
        assert_eq!(header_token(&headers), Some("other".to_string()));

        let headers = HeaderMap::new();
        assert_eq!(header_token(&headers), None);

        let uri: Uri = "/api/stream?foo=1&token=xyz".parse().expect("valid uri");
        assert_eq!(query_token(&uri), Some("xyz".to_string()));
        let uri: Uri = "/api/stream".parse().expect("valid uri");
        assert_eq!(query_token(&uri), None);
    }

    #[test]
    fn process_filter_matches_name_and_pid() {
        let mk = |pid: u32, name: &str| ProcessInfo {
            pid,
            parent_pid: None,
            name: name.to_string(),
            exe: None,
            cmd: None,
            cpu_percent: 0.0,
            memory_bytes: 0,
            virtual_memory_bytes: 0,
            status: "Run".to_string(),
            start_time_secs: 0,
            run_time_secs: 0,
            disk: Default::default(),
            thread_count: None,
            handle_count: None,
            priority: None,
            user: None,
            gpu_percent: 0.0,
            gpu_dedicated_bytes: 0,
            gpu_shared_bytes: 0,
        };
        let procs = vec![mk(10, "explorer.exe"), mk(20, "Chrome.exe"), mk(30, "code.exe")];
        assert_eq!(filter_processes(&procs, None).len(), 3);
        assert_eq!(filter_processes(&procs, Some("  ")).len(), 3);
        assert_eq!(filter_processes(&procs, Some("CHROME")).len(), 1);
        assert_eq!(filter_processes(&procs, Some("30"))[0].name, "code.exe");
        assert!(filter_processes(&procs, Some("nope")).is_empty());
    }
}
