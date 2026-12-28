//! Windows-facing system layer for TermScope.
//!
//! Responsibilities:
//! - [`Monitor`]: periodic sampling of system + per-process metrics (via `sysinfo`).
//! - [`win`] helpers: elevation check, OS-critical check, PID-identity-checked
//!   termination and working-set trimming (via Win32).
//!
//! The crate is split so that `termscope-core` stays platform-independent and
//! unit-testable, while every `unsafe` call into Win32 is contained here.

#[cfg(not(windows))]
compile_error!("termscope-sys currently targets Windows only");

pub mod autostart;
pub mod bridge;

mod gpu;
mod monitor;
mod win;

pub use bridge::{run_console_bridge, BridgeMessage};
pub use gpu::{GpuMonitor, GpuSample, ProcessGpuUsage};
pub use monitor::{quick_process_table, Monitor, ProcessIdentity};
pub use win::{
    current_pid, is_critical, is_elevated, process_extras, terminate_process, trim_working_set,
    ProcessExtras, SysError, TrimResult,
};
