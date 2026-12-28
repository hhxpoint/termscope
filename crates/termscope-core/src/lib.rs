//! TermScope core: the platform-independent heart of the project.
//!
//! This crate has no OS dependencies so it can be unit-tested anywhere and
//! reused by the CLI, the daemon and (later) the desktop shell.

pub mod history;
pub mod model;
pub mod policy;

pub use history::{HistoryRing, HistorySample};
pub use model::{
    collect_descendant_pids, collect_descendants, find_external_shells, sort_processes, DiskInfo,
    DiskUsage, ExternalTerminal, GpuEngineInfo, GpuInfo, NetworkInfo, ProcessInfo, ProcessLink,
    ProcessSort, Snapshot, SystemOverview, EXTERNAL_SHELL_NAMES, SNAPSHOT_SCHEMA_VERSION,
};
pub use policy::{KillDenyReason, KillDenied, SafetyPolicy, PROTECTED_WINDOWS_PROCESSES};
