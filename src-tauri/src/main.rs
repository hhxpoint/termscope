//! TermScope desktop shell.
//!
//! Responsibilities kept in native code:
//! - tray icon + hide-to-tray on window close
//! - single-instance focus
//! - opt-in "start with Windows" via HKCU Run
//! - hosting the sampling collector, terminal manager and the loopback
//!   HTTP/WebSocket API that the web UI and agents both consume
//!
//! The UI itself is a static web bundle that talks to the loopback API with a
//! persisted bearer token, so the same frontend can be developed in a browser
//! against `termscope serve`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};

use termscope_daemon::{spawn_collector, AppState, CollectorConfig, CollectorHandle};
use termscope_terminal::TerminalManager;

const DEFAULT_PORT: u16 = 47921;
const DEFAULT_INTERVAL_MS: u64 = 1000;
const DEFAULT_HISTORY: usize = 900;

struct AppRuntime {
    /// Owning this handle keeps the sampler thread alive for the process
    /// lifetime (dropping it joins the thread).
    _collector: CollectorHandle,
    config: AppConfig,
    api_bound: bool,
    minimized: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AppConfig {
    token: String,
    port: u16,
    interval_ms: u64,
    history: usize,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            token: termscope_daemon::generate_token(),
            port: DEFAULT_PORT,
            interval_ms: DEFAULT_INTERVAL_MS,
            history: DEFAULT_HISTORY,
        }
    }
}

fn config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("TermScope").join("config.json")
}

fn load_config() -> AppConfig {
    let path = config_path();
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => {
            let config = AppConfig::default();
            save_config(&config);
            config
        }
    }
}

fn save_config(config: &AppConfig) {
    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(config) {
        let _ = fs::write(path, text);
    }
}

fn apply_autostart(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe().map_err(|err| err.to_string())?;
        termscope_sys::autostart::enable(&exe, &["--minimized"])?;
        Ok(())
    } else {
        termscope_sys::autostart::disable()
    }
}

fn autostart_enabled() -> bool {
    termscope_sys::autostart::is_enabled()
}

#[derive(Serialize)]
struct AppInfo {
    version: &'static str,
    api_base: String,
    token: String,
    port: u16,
    elevated: bool,
    autostart: bool,
    api_bound: bool,
    minimized: bool,
    config_path: String,
    default_shell: String,
}

#[tauri::command]
fn app_info(runtime: State<'_, AppRuntime>) -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        api_base: format!("http://127.0.0.1:{}", runtime.config.port),
        token: runtime.config.token.clone(),
        port: runtime.config.port,
        elevated: termscope_sys::is_elevated(),
        autostart: autostart_enabled(),
        api_bound: runtime.api_bound,
        minimized: runtime.minimized,
        config_path: config_path().to_string_lossy().into_owned(),
        default_shell: std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string()),
    }
}

#[tauri::command]
fn set_autostart(enabled: bool) -> Result<bool, String> {
    apply_autostart(enabled)?;
    Ok(autostart_enabled())
}

/// Labels for additional windows created at runtime (`win-1`, `win-2`, ...).
static EXTRA_WINDOW_SEQ: AtomicU32 = AtomicU32::new(1);

/// Opens another TermScope window backed by the same collector, terminal
/// manager and loopback API. Multiple windows are the supported way to "run
/// TermScope a second time" — like extra windows of a browser or terminal app.
fn open_new_window(app: &AppHandle) -> tauri::Result<String> {
    let seq = EXTRA_WINDOW_SEQ.fetch_add(1, Ordering::SeqCst);
    let label = format!("win-{seq}");
    // Must run off the main thread: WebView2 creation blocks on callbacks that
    // the main event loop has to pump (wry#583).
    let window = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
        .title("TermScope")
        .inner_size(1320.0, 860.0)
        .min_inner_size(1000.0, 640.0)
        .center()
        .build()?;
    let _ = window.set_focus();
    Ok(label)
}

fn open_new_window_in_thread(app: &AppHandle) {
    let handle = app.clone();
    std::thread::spawn(move || {
        if let Err(err) = open_new_window(&handle) {
            tracing::error!("failed to open new window: {err}");
            show_main_window(&handle);
        }
    });
}

#[tauri::command]
async fn new_window(app: AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || open_new_window(&app))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Hidden helper mode used by the terminal manager's external-terminal bridge.
fn console_bridge_target() -> Option<u32> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--console-bridge") {
        return Some(args.next().and_then(|value| value.parse().ok()).unwrap_or(0));
    }
    None
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "show", "显示 TermScope", true, None::<&str>)?;
    let new_window_item = MenuItem::with_id(app, "new-window", "新建窗口", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &new_window_item, &separator, &quit_item])?;

    let mut builder = TrayIconBuilder::with_id("termscope-tray")
        .tooltip("TermScope - 终端与进程驾驶舱")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_main_window(app),
            "new-window" => open_new_window_in_thread(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

fn main() {
    if let Some(pid) = console_bridge_target() {
        std::process::exit(termscope_sys::run_console_bridge(pid));
    }
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // Launching the executable again opens another window instead of
            // just focusing the existing one. The autostart entry passes
            // `--minimized`, which should only bring up the main window.
            if args.iter().any(|arg| arg == "--minimized") {
                show_main_window(app);
            } else {
                open_new_window_in_thread(app);
            }
        }))
        .setup(|app| {
            let config = load_config();
            let minimized = std::env::args().any(|arg| arg == "--minimized");
            let interval_ms = config.interval_ms.max(200);

            let collector = spawn_collector(CollectorConfig {
                interval: Duration::from_millis(interval_ms),
                history_capacity: config.history,
            })?;
            let terminals = std::sync::Arc::new(TerminalManager::new());
            let api_state = AppState::with_terminals(
                config.token.clone(),
                &collector,
                interval_ms,
                std::sync::Arc::clone(&terminals),
            );

            // Host the loopback API on its own runtime thread so a slow HTTP
            // client can never stall the UI thread or the sampler.
            let api_port = config.port;
            let (bound_tx, bound_rx) = std::sync::mpsc::channel::<bool>();
            std::thread::Builder::new()
                .name("termscope-api".to_string())
                .spawn(move || {
                    let runtime = match tokio::runtime::Builder::new_multi_thread()
                        .worker_threads(2)
                        .enable_all()
                        .build()
                    {
                        Ok(runtime) => runtime,
                        Err(err) => {
                            tracing::error!("failed to build API runtime: {err}");
                            let _ = bound_tx.send(false);
                            return;
                        }
                    };
                    runtime.block_on(async move {
                        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], api_port));
                        match tokio::net::TcpListener::bind(addr).await {
                            Ok(listener) => {
                                let _ = bound_tx.send(true);
                                tracing::info!("TermScope API listening on http://{addr}");
                                let shutdown = std::future::pending::<()>();
                                if let Err(err) =
                                    termscope_daemon::serve(listener, api_state, shutdown).await
                                {
                                    tracing::error!("API server stopped: {err}");
                                }
                            }
                            Err(err) => {
                                tracing::error!("failed to bind API on {addr}: {err}");
                                let _ = bound_tx.send(false);
                            }
                        }
                    });
                })
                .map_err(|err| format!("spawn API thread: {err}"))?;
            let api_bound = bound_rx
                .recv_timeout(Duration::from_secs(3))
                .unwrap_or(false);

            app.manage(AppRuntime {
                _collector: collector,
                config,
                api_bound,
                minimized,
            });

            build_tray(app.handle())?;

            if minimized {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the main window hides TermScope to the tray; extra
            // windows (win-*) close normally like regular windows. Quit from
            // the tray menu to stop the backend.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![app_info, set_autostart, new_window])
        .build(tauri::generate_context!())
        .expect("failed to build TermScope application")
        .run(|_, _| {});
}
