//! Sampling loop built on `sysinfo`.
//!
//! `Monitor` owns the sysinfo handles so repeated [`Monitor::sample`] calls
//! compute CPU percentages from the delta between consecutive refreshes.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sysinfo::{Disks, Networks, ProcessesToUpdate, System};
use termscope_core::{
    DiskInfo, DiskUsage, NetworkInfo, ProcessInfo, Snapshot, SystemOverview,
    SNAPSHOT_SCHEMA_VERSION,
};

/// sysinfo needs two refreshes separated by a short interval before CPU
/// numbers are meaningful. Its Windows backend only primes the previous
/// per-process CPU counters on the *second* refresh (the first one runs too
/// soon after creating the process entries), so `Monitor::new` performs two
/// warm-up refreshes and leaves at least one interval before the first sample.
const WARMUP: Duration = Duration::from_millis(250);

pub struct Monitor {
    sys: System,
    disks: Disks,
    networks: Networks,
    hostname: Option<String>,
    os_version: Option<String>,
    seq: u64,
}

/// Minimal process identity row for fast tree operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub name: String,
    pub start_time_secs: u64,
}

/// Enumerates current processes without the CPU warm-up [`Monitor::new`]
/// needs. Cheap enough for request/response paths such as closing a terminal
/// session; sorted by PID for determinism.
pub fn quick_process_table() -> Vec<ProcessIdentity> {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let mut rows: Vec<ProcessIdentity> = sys
        .processes()
        .iter()
        .map(|(pid, p)| ProcessIdentity {
            pid: pid.as_u32(),
            parent_pid: p.parent().map(|parent| parent.as_u32()),
            name: p.name().to_string_lossy().into_owned(),
            start_time_secs: p.start_time(),
        })
        .collect();
    rows.sort_by_key(|row| row.pid);
    rows
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

impl Monitor {
    pub fn new() -> Self {
        let mut sys = System::new();
        sys.refresh_memory();
        sys.refresh_cpu_usage();
        sys.refresh_processes(ProcessesToUpdate::All, true);

        // First refresh just creates the process entries with zeroed CPU
        // counters; the second one (after one interval) records the baseline
        // that the first `sample()` will diff against.
        std::thread::sleep(WARMUP);
        sys.refresh_processes(ProcessesToUpdate::All, true);
        std::thread::sleep(WARMUP);

        let disks = Disks::new_with_refreshed_list();
        let networks = Networks::new_with_refreshed_list();

        Self {
            sys,
            disks,
            networks,
            hostname: System::host_name(),
            os_version: System::long_os_version().or_else(System::os_version),
            seq: 0,
        }
    }

    /// Refreshes everything and returns a complete snapshot.
    pub fn sample(&mut self) -> Snapshot {
        self.sys.refresh_memory();
        self.sys.refresh_cpu_usage();
        self.sys.refresh_processes(ProcessesToUpdate::All, true);
        self.disks.refresh(true);
        self.networks.refresh(true);

        self.seq += 1;
        let taken_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let cpu_count = self.sys.cpus().len();
        // sysinfo reports per-process CPU relative to a single core (100% ==
        // one saturated core). Dividing by the core count gives the 0..=100
        // share-of-machine figure Task Manager shows.
        let core_divisor = cpu_count.max(1) as f32;

        let mut processes: Vec<ProcessInfo> = self
            .sys
            .processes()
            .iter()
            .map(|(pid, p)| {
                let disk = p.disk_usage();
                let cmd = p.cmd();
                ProcessInfo {
                    pid: pid.as_u32(),
                    parent_pid: p.parent().map(|parent| parent.as_u32()),
                    name: p.name().to_string_lossy().into_owned(),
                    exe: p.exe().map(|path| path.to_string_lossy().into_owned()),
                    cmd: if cmd.is_empty() {
                        None
                    } else {
                        Some(
                            cmd.iter()
                                .map(|arg| arg.to_string_lossy())
                                .collect::<Vec<_>>()
                                .join(" "),
                        )
                    },
                    cpu_percent: (p.cpu_usage() / core_divisor).clamp(0.0, 100.0),
                    memory_bytes: p.memory(),
                    virtual_memory_bytes: p.virtual_memory(),
                    status: p.status().to_string(),
                    start_time_secs: p.start_time(),
                    run_time_secs: p.run_time(),
                    disk: DiskUsage {
                        read_bytes: disk.read_bytes,
                        written_bytes: disk.written_bytes,
                        total_read_bytes: disk.total_read_bytes,
                        total_written_bytes: disk.total_written_bytes,
                    },
                }
            })
            .collect();
        // HashMap iteration order is random; keep snapshots stable.
        processes.sort_by_key(|p| p.pid);

        let disks = self
            .disks
            .list()
            .iter()
            .map(|d| DiskInfo {
                name: d.name().to_string_lossy().into_owned(),
                mount_point: d.mount_point().to_string_lossy().into_owned(),
                file_system: d.file_system().to_string_lossy().into_owned(),
                kind: format!("{:?}", d.kind()),
                total_bytes: d.total_space(),
                available_bytes: d.available_space(),
                removable: d.is_removable(),
            })
            .collect();

        let networks = self
            .networks
            .iter()
            .map(|(interface, data)| NetworkInfo {
                interface: interface.to_string(),
                received_bytes: data.received(),
                transmitted_bytes: data.transmitted(),
                total_received_bytes: data.total_received(),
                total_transmitted_bytes: data.total_transmitted(),
            })
            .collect();

        let process_count = processes.len();
        let system = SystemOverview {
            hostname: self.hostname.clone(),
            os_version: self.os_version.clone(),
            cpu_percent: self.sys.global_cpu_usage().clamp(0.0, 100.0),
            per_core_percent: self.sys.cpus().iter().map(|c| c.cpu_usage()).collect(),
            cpu_count,
            mem_total_bytes: self.sys.total_memory(),
            mem_used_bytes: self.sys.used_memory(),
            mem_available_bytes: self.sys.available_memory(),
            swap_total_bytes: self.sys.total_swap(),
            swap_used_bytes: self.sys.used_swap(),
            uptime_secs: System::uptime(),
            process_count,
            disks,
            networks,
        };

        Snapshot {
            schema_version: SNAPSHOT_SCHEMA_VERSION,
            seq: self.seq,
            taken_at_ms,
            system,
            processes,
        }
    }
}
