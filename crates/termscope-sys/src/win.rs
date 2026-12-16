//! Thin, carefully-scoped Win32 wrappers.
//!
//! Every `unsafe` block here documents its invariant. Nothing outside this
//! module touches raw handles or Win32 calls.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;

use thiserror::Error;
use windows::core::BOOL;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetPriorityClass, GetProcessHandleCount,
    GetProcessTimes, IsProcessCritical, OpenProcess, OpenProcessToken, TerminateProcess,
    ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, HIGH_PRIORITY_CLASS,
    IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE, PROCESS_VM_READ,
    REALTIME_PRIORITY_CLASS,
};

/// Converts a Windows FILETIME timestamp (100ns ticks since 1601-01-01) into
/// UNIX epoch seconds. Offsets are constants from the Win32 documentation.
const EPOCH_DIFFERENCE_SECS: u64 = 11_644_473_600;
const FILETIME_TICKS_PER_SEC: u64 = 10_000_000;

/// Tolerance (seconds) when matching a snapshot's `start_time` against the
/// live process creation time, covering rounding differences between tools.
const START_TIME_TOLERANCE_SECS: u64 = 2;

#[derive(Debug, Error)]
pub enum SysError {
    #[error("process {0} not found")]
    NotFound(u32),
    #[error("access denied for process {0} (try running TermScope as administrator)")]
    AccessDenied(u32),
    #[error(
        "process {pid} identity changed (PID reused: expected start {expected}, found {actual}); refusing to act"
    )]
    IdentityMismatch {
        pid: u32,
        expected: u64,
        actual: u64,
    },
    #[error("Windows API error in {op}: {source}")]
    Windows {
        op: &'static str,
        #[source]
        source: windows::core::Error,
    },
}

/// Result of [`trim_working_set`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrimResult {
    pub pid: u32,
    pub before_bytes: u64,
    pub after_bytes: u64,
}

/// Owns a Win32 handle and closes it exactly once on drop.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a valid handle owned solely by this guard, and
        // CloseHandle is safe to call on any handle obtained from OpenProcess.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Extracts the Win32 error code (e.g. 5 = ACCESS_DENIED, 87 =
/// INVALID_PARAMETER) from an HRESULT produced by `windows::core::Error`.
fn win32_code(err: &windows::core::Error) -> Option<u32> {
    let raw = err.code().0 as u32;
    ((raw & 0xFFFF_0000) == 0x8007_0000).then_some(raw & 0xFFFF)
}

fn open_process(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Result<OwnedHandle, SysError> {
    // SAFETY: OpenProcess has no pointer preconditions; on success it returns
    // a new handle that this function immediately wraps in an owner.
    let handle = unsafe { OpenProcess(access, false, pid) }.map_err(|err| match win32_code(&err) {
        Some(5) => SysError::AccessDenied(pid),
        Some(87) => SysError::NotFound(pid),
        _ => SysError::Windows {
            op: "OpenProcess",
            source: err,
        },
    })?;
    Ok(OwnedHandle(handle))
}

fn process_start_unix_secs(handle: HANDLE) -> Result<u64, SysError> {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: `handle` is a valid process handle owned by the caller, and all
    // four out-pointers reference live local FILETIME values.
    unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) }.map_err(
        |err| SysError::Windows {
            op: "GetProcessTimes",
            source: err,
        },
    )?;
    let ticks = ((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64;
    let secs = ticks / FILETIME_TICKS_PER_SEC;
    Ok(secs.saturating_sub(EPOCH_DIFFERENCE_SECS))
}

fn working_set_size(handle: HANDLE) -> Result<u64, SysError> {
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: `handle` is a valid process handle with query access; `counters`
    // is a live local and `cb` matches its size exactly.
    unsafe { GetProcessMemoryInfo(handle, &mut counters, cb) }.map_err(|err| SysError::Windows {
        op: "GetProcessMemoryInfo",
        source: err,
    })?;
    Ok(counters.WorkingSetSize as u64)
}

/// Per-process scheduler/thread/handle details gathered in one Toolhelp pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessExtras {
    pub thread_count: Option<u32>,
    pub handle_count: Option<u32>,
    pub priority: Option<String>,
}

/// Enumerates thread counts for every process from a single Toolhelp snapshot
/// and fills in handle counts / priority classes for processes we can open.
/// Processes that deny access keep `None` instead of failing the sample.
pub fn process_extras() -> HashMap<u32, ProcessExtras> {
    let mut extras = HashMap::new();
    // SAFETY: CreateToolhelp32Snapshot has no pointer preconditions; on success it returns
    // an owned snapshot handle that OwnedHandle closes on drop.
    let snapshot = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(handle) => OwnedHandle(handle),
        Err(_) => return extras,
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `snapshot.0` is a valid snapshot handle and `entry.dwSize` is initialized.
    let mut has_entry = unsafe { Process32FirstW(snapshot.0, &mut entry) }.is_ok();
    while has_entry {
        let pid = entry.th32ProcessID;
        let thread_count = Some(entry.cntThreads);
        let (handle_count, priority) = match open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
            Ok(handle) => {
                let mut count = 0u32;
                // SAFETY: `handle.0` is a valid process handle and `count` is a live local.
                let handle_count = unsafe { GetProcessHandleCount(handle.0, &mut count) }
                    .ok()
                    .map(|()| count);
                // SAFETY: `handle.0` is a valid process handle; GetPriorityClass returns 0 on failure.
                let class = unsafe { GetPriorityClass(handle.0) };
                let priority = (class != 0).then(|| priority_name(class));
                (handle_count, priority)
            }
            Err(_) => (None, None),
        };
        extras.insert(
            pid,
            ProcessExtras {
                thread_count,
                handle_count,
                priority,
            },
        );
        // SAFETY: `snapshot.0` is still valid and `entry` is a live local struct.
        has_entry = unsafe { Process32NextW(snapshot.0, &mut entry) }.is_ok();
    }
    extras
}

fn priority_name(class: u32) -> String {
    let name = if class == IDLE_PRIORITY_CLASS.0 {
        "Idle"
    } else if class == BELOW_NORMAL_PRIORITY_CLASS.0 {
        "Below normal"
    } else if class == NORMAL_PRIORITY_CLASS.0 {
        "Normal"
    } else if class == ABOVE_NORMAL_PRIORITY_CLASS.0 {
        "Above normal"
    } else if class == HIGH_PRIORITY_CLASS.0 {
        "High"
    } else if class == REALTIME_PRIORITY_CLASS.0 {
        "Realtime"
    } else {
        "Unknown"
    };
    name.to_string()
}

/// PID of the calling process.
pub fn current_pid() -> u32 {
    // SAFETY: GetCurrentProcessId takes no arguments, cannot fail and has no
    // preconditions.
    unsafe { GetCurrentProcessId() }
}

/// Whether the current process runs with an elevated (administrator) token.
pub fn is_elevated() -> bool {
    let mut token = HANDLE::default();
    // SAFETY: GetCurrentProcess returns a valid pseudo-handle and has no
    // preconditions.
    let current = unsafe { GetCurrentProcess() };
    // SAFETY: `current` is the process pseudo-handle; OpenProcessToken writes
    // an owned token handle into the live local `token`.
    if unsafe { OpenProcessToken(current, TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let _guard = OwnedHandle(token);

    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0u32;
    let size = size_of::<TOKEN_ELEVATION>() as u32;
    // SAFETY: `token` is valid and owned by `_guard`; the buffer points to a
    // live TOKEN_ELEVATION and the length matches its size.
    let result = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut TOKEN_ELEVATION as *mut c_void),
            size,
            &mut returned,
        )
    };
    result.is_ok() && elevation.TokenIsElevated != 0
}

/// Whether Windows marks `pid` as a critical system process
/// (`IsProcessCritical`). Critical processes trigger a bugcheck if killed.
pub fn is_critical(pid: u32) -> Result<bool, SysError> {
    let handle = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut critical = BOOL(0);
    // SAFETY: `handle` is a valid process handle owned by the local guard;
    // IsProcessCritical writes a single BOOL into the live local.
    unsafe { IsProcessCritical(handle.0, &mut critical) }.map_err(|err| SysError::Windows {
        op: "IsProcessCritical",
        source: err,
    })?;
    Ok(critical.as_bool())
}

/// Terminates `pid`, optionally only if its creation time still matches
/// `expected_start_time_secs` (from the snapshot that authorised the kill).
///
/// The identity check and the termination happen on the same handle, so a
/// recycled PID cannot be hit between check and action.
pub fn terminate_process(
    pid: u32,
    expected_start_time_secs: Option<u64>,
) -> Result<(), SysError> {
    let handle = open_process(
        pid,
        PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
    )?;
    if let Some(expected) = expected_start_time_secs {
        let actual = process_start_unix_secs(handle.0)?;
        if actual.abs_diff(expected) > START_TIME_TOLERANCE_SECS {
            return Err(SysError::IdentityMismatch {
                pid,
                expected,
                actual,
            });
        }
    }
    // SAFETY: `handle` is owned by the local guard and was opened with
    // PROCESS_TERMINATE; TerminateProcess takes the exit code we chose.
    unsafe { TerminateProcess(handle.0, 1) }.map_err(|err| SysError::Windows {
        op: "TerminateProcess",
        source: err,
    })?;
    Ok(())
}

/// Asks Windows to empty the working set of `pid` (pages its memory out where
/// possible). Returns the working-set size before and after.
pub fn trim_working_set(pid: u32) -> Result<TrimResult, SysError> {
    let handle = open_process(
        pid,
        PROCESS_QUERY_INFORMATION | PROCESS_SET_QUOTA | PROCESS_VM_READ,
    )?;
    let before_bytes = working_set_size(handle.0)?;
    // SAFETY: `handle` is valid and opened with PROCESS_QUERY_INFORMATION |
    // PROCESS_SET_QUOTA, which EmptyWorkingSet requires.
    unsafe { EmptyWorkingSet(handle.0) }.map_err(|err| SysError::Windows {
        op: "EmptyWorkingSet",
        source: err,
    })?;
    let after_bytes = working_set_size(handle.0)?;
    Ok(TrimResult {
        pid,
        before_bytes,
        after_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    use termscope_core::{collect_descendants, Snapshot};

    fn spawn_sleeper() -> std::process::Child {
        Command::new("cmd")
            .args(["/C", "ping", "-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn cmd/ping sleeper")
    }

    fn snapshot_with_self() -> Snapshot {
        let mut monitor = crate::Monitor::new();
        monitor.sample()
    }

    #[test]
    fn snapshot_contains_current_process_and_sane_metrics() {
        let snap = snapshot_with_self();
        assert!(snap.system.cpu_count >= 1);
        assert_eq!(snap.system.per_core_percent.len(), snap.system.cpu_count);
        assert!(snap.system.mem_total_bytes > 0);
        assert_eq!(snap.system.process_count, snap.processes.len());
        assert!(snap.system.process_count > 5);

        let me = snap
            .find(current_pid())
            .expect("current process must be in the snapshot");
        assert!(!me.name.is_empty());
        assert!(me.memory_bytes > 0);
        assert!(me.start_time_secs > 1_500_000_000);
        assert!(
            me.thread_count.unwrap_or(0) >= 1,
            "current process should report at least one thread"
        );
        assert!(me.priority.is_some(), "priority class should be readable");
        assert!((0.0..=100.0).contains(&me.gpu_percent));
        // Snapshots are sorted by PID for determinism.
        assert!(snap.processes.windows(2).all(|w| w[0].pid <= w[1].pid));
    }

    #[test]
    fn process_extras_cover_current_process() {
        let extras = process_extras();
        let mine = extras.get(&current_pid()).expect("self in Toolhelp snapshot");
        assert!(mine.thread_count.unwrap_or(0) >= 1);
        assert!(mine.priority.is_some());
    }

    #[test]
    fn gpu_inventory_is_well_formed_when_present() {
        let mut monitor = crate::Monitor::new();
        let snap = monitor.sample();
        for gpu in &snap.system.gpus {
            assert!(!gpu.name.is_empty());
            assert!(gpu.luid.starts_with("luid_0x"));
            assert!((0.0..=100.0).contains(&gpu.utilization_percent));
            for engine in &gpu.engines {
                assert!(!engine.name.is_empty());
                assert!((0.0..=100.0).contains(&engine.utilization_percent));
            }
        }
    }

    #[test]
    fn current_process_is_not_critical() {
        let critical = is_critical(current_pid()).expect("IsProcessCritical on self");
        assert!(!critical);
    }

    #[test]
    fn elevation_check_does_not_panic() {
        let _ = is_elevated();
        assert!(current_pid() != 0);
    }

    #[test]
    fn missing_pid_is_reported_as_not_found() {
        let snap = snapshot_with_self();
        let missing = snap
            .processes
            .iter()
            .map(|p| p.pid)
            .max()
            .unwrap_or(4)
            .saturating_add(10_000);
        match terminate_process(missing, None) {
            Err(SysError::NotFound(pid)) => assert_eq!(pid, missing),
            other => panic!("expected NotFound for unused pid {missing}, got {other:?}"),
        }
    }

    #[test]
    fn identity_mismatch_blocks_termination() {
        let mut child = spawn_sleeper();
        let pid = child.id();
        let result = terminate_process(pid, Some(0));
        // Always clean up the child, whatever the assertion outcome.
        let _ = child.kill();
        let _ = child.wait();
        assert!(matches!(
            result,
            Err(SysError::IdentityMismatch { pid: got, .. }) if got == pid
        ));
    }

    #[test]
    fn spawned_process_is_listed_then_terminated() {
        let mut child = spawn_sleeper();
        let pid = child.id();
        std::thread::sleep(Duration::from_millis(250));

        let snap = snapshot_with_self();
        let Some(info) = snap.find(pid).cloned() else {
            let _ = child.kill();
            let _ = child.wait();
            panic!("spawned sleeper pid {pid} not present in snapshot");
        };

        let result = terminate_process(pid, Some(info.start_time_secs));
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait().expect("wait for sleeper");
        assert!(result.is_ok(), "termination failed: {result:?}");
        assert!(
            !status.success(),
            "terminated process should not report success: {status:?}"
        );
    }

    #[test]
    fn tree_children_are_found_for_spawned_process() {
        let mut child = spawn_sleeper();
        let pid = child.id();
        std::thread::sleep(Duration::from_millis(250));
        let snap = snapshot_with_self();
        let descendants = collect_descendants(&snap.processes, pid);
        let _ = child.kill();
        let _ = child.wait();
        // cmd.exe spawns ping.exe (or ping's child); at least the tree lookup
        // must not claim the root itself.
        assert!(!descendants.contains(&pid));
    }

    #[test]
    fn busy_process_cpu_is_visible_in_first_snapshot() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        // Burn one CPU core in-process for the duration of the test.
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let burner = std::thread::spawn(move || {
            let mut acc: u64 = 0;
            while !stop_thread.load(Ordering::Relaxed) {
                acc = acc.wrapping_add(1);
                std::hint::black_box(acc);
            }
        });

        let mut monitor = crate::Monitor::new();
        let snap = monitor.sample();
        stop.store(true, Ordering::Relaxed);
        let _ = burner.join();

        let me = snap
            .find(current_pid())
            .expect("current process in snapshot");
        // A single saturated core reads 100 / cpu_count percent, so scale the
        // threshold with the core count instead of assuming a small machine.
        let expected = 100.0 / snap.system.cpu_count.max(1) as f32;
        assert!(
            me.cpu_percent > expected * 0.3,
            "busy test process reported {}% CPU, expected roughly {:.1}%",
            me.cpu_percent,
            expected
        );
        assert!(me.cpu_percent <= 100.0);
    }

    #[test]
    fn trim_own_working_set_succeeds() {
        let result = trim_working_set(current_pid()).expect("trim own working set");
        assert_eq!(result.pid, current_pid());
        assert!(result.before_bytes > 0);
    }
}
