//! Serializable snapshot model shared by the CLI, the HTTP API and the UI.

use serde::{Deserialize, Serialize};

/// Bumped whenever the JSON shape of [`Snapshot`] changes incompatibly.
pub const SNAPSHOT_SCHEMA_VERSION: u32 = 2;

/// Per-engine GPU utilization inside one adapter (e.g. `3D`, `Copy`,
/// `Video Decode`). `utilization_percent` is the share of time the engine
/// was busy during the sampling window (`0.0..=100.0`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuEngineInfo {
    pub name: String,
    pub utilization_percent: f32,
}

/// One GPU adapter with live utilization and memory counters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuInfo {
    /// Zero-based DXGI enumeration index among hardware adapters.
    pub index: u32,
    pub name: String,
    /// Normalised vendor label: `NVIDIA`, `AMD`, `Intel`, `Microsoft` or `Other`.
    pub vendor: String,
    pub vendor_id: u32,
    pub device_id: u32,
    /// Canonical adapter LUID key, e.g. `luid_0x00000000_0x00014E99`.
    pub luid: String,
    /// Total dedicated video memory reported by DXGI (64-bit safe).
    pub dedicated_video_memory_bytes: u64,
    /// System memory the adapter may borrow (shared GPU memory).
    pub shared_system_memory_bytes: u64,
    pub dedicated_system_memory_bytes: u64,
    /// Overall GPU utilization: the busiest engine (Task Manager semantics).
    pub utilization_percent: f32,
    /// Dedicated memory currently in use (`GPU Adapter Memory` counter).
    pub dedicated_used_bytes: u64,
    /// Shared memory currently in use.
    pub shared_used_bytes: u64,
    pub total_committed_bytes: u64,
    /// Per-engine breakdown (busiest first).
    pub engines: Vec<GpuEngineInfo>,
}

/// A single process as observed at one sampling instant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub name: String,
    /// Full path of the executable when it could be read.
    pub exe: Option<String>,
    /// Command line joined with spaces (lossy) when available.
    pub cmd: Option<String>,
    /// Share of the machine's total CPU capacity in percent (`0.0..=100.0`).
    ///
    /// A single fully busy core on an 8-core machine reads `12.5`, matching
    /// Task Manager's notion of CPU usage.
    pub cpu_percent: f32,
    /// Resident / working-set memory in bytes.
    pub memory_bytes: u64,
    pub virtual_memory_bytes: u64,
    pub status: String,
    /// Process creation time, seconds since the UNIX epoch.
    ///
    /// Together with `pid` this identifies a process instance, which lets us
    /// refuse to act on a recycled PID.
    pub start_time_secs: u64,
    pub run_time_secs: u64,
    pub disk: DiskUsage,
    /// Number of threads in the process (`Toolhelp` snapshot), when readable.
    pub thread_count: Option<u32>,
    /// Open kernel handles (`GetProcessHandleCount`); `None` when access is denied.
    pub handle_count: Option<u32>,
    /// Scheduler priority class, e.g. `Normal`, `High`, `Below normal`.
    pub priority: Option<String>,
    /// Owning user name when it could be resolved from the process token.
    pub user: Option<String>,
    /// GPU utilization for this process: sum of engine utilization percentages,
    /// capped at 100. `0.0` when the process is not using the GPU.
    pub gpu_percent: f32,
    /// Dedicated GPU memory in use by this process.
    pub gpu_dedicated_bytes: u64,
    /// Shared GPU memory in use by this process.
    pub gpu_shared_bytes: u64,
}

/// Per-process disk I/O. `read_bytes`/`written_bytes` are deltas since the
/// previous sample, the `total_*` counters are cumulative since process start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskUsage {
    pub read_bytes: u64,
    pub written_bytes: u64,
    pub total_read_bytes: u64,
    pub total_written_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskInfo {
    pub name: String,
    pub mount_point: String,
    pub file_system: String,
    pub kind: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub removable: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkInfo {
    pub interface: String,
    /// Bytes received since the previous sample.
    pub received_bytes: u64,
    /// Bytes transmitted since the previous sample.
    pub transmitted_bytes: u64,
    pub total_received_bytes: u64,
    pub total_transmitted_bytes: u64,
}

/// Machine-wide metrics at one sampling instant.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SystemOverview {
    pub hostname: Option<String>,
    pub os_version: Option<String>,
    /// Total CPU usage across all cores in percent (`0.0..=100.0`).
    pub cpu_percent: f32,
    pub per_core_percent: Vec<f32>,
    pub cpu_count: usize,
    pub mem_total_bytes: u64,
    pub mem_used_bytes: u64,
    pub mem_available_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub uptime_secs: u64,
    pub process_count: usize,
    pub disks: Vec<DiskInfo>,
    pub networks: Vec<NetworkInfo>,
    /// Hardware GPU adapters with live utilization/memory. Empty when no GPU
    /// or when GPU counters are unavailable (VMs, remote sessions, older
    /// Windows builds); consumers must treat emptiness as "not available".
    pub gpus: Vec<GpuInfo>,
}

/// One complete observation of the machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub schema_version: u32,
    pub seq: u64,
    /// UNIX epoch milliseconds.
    pub taken_at_ms: u64,
    pub system: SystemOverview,
    pub processes: Vec<ProcessInfo>,
}

impl Snapshot {
    pub fn find(&self, pid: u32) -> Option<&ProcessInfo> {
        self.processes.iter().find(|p| p.pid == pid)
    }
}

/// An interactive shell running outside TermScope (Windows Terminal tab,
/// classic console window, IDE terminal, Win+R shell …) discovered live from
/// a process snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalTerminal {
    pub pid: u32,
    pub name: String,
    pub parent_pid: Option<u32>,
    /// Host process that most likely owns the terminal window
    /// (`WindowsTerminal.exe`, `Code.exe`, explorer, …).
    pub parent_name: Option<String>,
    pub cmd: Option<String>,
    pub user: Option<String>,
    pub run_time_secs: u64,
}

/// Shell images that represent interactive consoles worth mirroring.
pub const EXTERNAL_SHELL_NAMES: &[&str] = &["cmd.exe", "powershell.exe", "pwsh.exe"];

fn is_non_interactive_shell(name_lower: &str, command_line: &str) -> bool {
    let args: Vec<String> = command_line
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();
    match name_lower {
        "cmd.exe" => args.iter().any(|arg| arg == "/c"),
        "powershell.exe" | "pwsh.exe" => args.iter().any(|arg| {
            matches!(
                arg.as_str(),
                "-command" | "-c" | "-encodedcommand" | "-enc" | "-ec"
            )
        }),
        _ => true,
    }
}

/// Hosts that merely broker a console for the real terminal application; their
/// own parent is shown as the terminal owner instead.
fn is_console_broker(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "openconsole.exe" | "conhost.exe"
    )
}

/// Finds interactive shell processes that are not managed/attached by
/// TermScope. Every PID in `excluded_root_pids` and all of its descendants are
/// ignored, so shells running *inside* TermScope sessions (or already mirrored
/// external terminals) never show up as new candidates.
pub fn find_external_shells(
    processes: &[ProcessInfo],
    excluded_root_pids: &[u32],
) -> Vec<ExternalTerminal> {
    use std::collections::{HashMap, HashSet};

    let links: Vec<ProcessLink> = processes
        .iter()
        .map(|p| ProcessLink {
            pid: p.pid,
            parent_pid: p.parent_pid,
        })
        .collect();
    let mut excluded: HashSet<u32> = HashSet::new();
    for &root in excluded_root_pids {
        excluded.insert(root);
        for child in collect_descendant_pids(&links, root) {
            excluded.insert(child);
        }
    }
    let by_pid: HashMap<u32, &ProcessInfo> = processes.iter().map(|p| (p.pid, p)).collect();

    let mut found: Vec<ExternalTerminal> = Vec::new();
    for p in processes {
        let lower = p.name.to_ascii_lowercase();
        if !EXTERNAL_SHELL_NAMES.contains(&lower.as_str()) || excluded.contains(&p.pid) {
            continue;
        }
        if let Some(cmd) = &p.cmd {
            if is_non_interactive_shell(&lower, cmd) {
                continue;
            }
        }
        let mut parent_pid = p.parent_pid;
        let mut parent_name = parent_pid
            .and_then(|pid| by_pid.get(&pid))
            .map(|parent| parent.name.clone());
        // Skip console brokers (OpenConsole/conhost) to show the terminal app.
        if let Some(name) = &parent_name {
            if is_console_broker(name) {
                if let Some(broker) = parent_pid.and_then(|pid| by_pid.get(&pid)) {
                    parent_pid = broker.parent_pid;
                    parent_name = parent_pid
                        .and_then(|pid| by_pid.get(&pid))
                        .map(|parent| parent.name.clone());
                }
            }
        }
        found.push(ExternalTerminal {
            pid: p.pid,
            name: p.name.clone(),
            parent_pid,
            parent_name,
            cmd: p.cmd.clone(),
            user: p.user.clone(),
            run_time_secs: p.run_time_secs,
        });
    }
    found.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.pid.cmp(&b.pid))
    });
    found
}

/// Sort orders understood by the CLI and the HTTP API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProcessSort {
    #[default]
    Cpu,
    Memory,
    Pid,
    Name,
}

impl ProcessSort {
    /// Parses the wire/CLI spelling. `mem` and `memory` are both accepted.
    pub fn parse(input: &str) -> Option<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "cpu" => Some(Self::Cpu),
            "mem" | "memory" => Some(Self::Memory),
            "pid" => Some(Self::Pid),
            "name" => Some(Self::Name),
            _ => None,
        }
    }
}

/// Sorts in place with a deterministic tie-breaker on PID so that repeated
/// `ps` calls over identical data produce identical output.
pub fn sort_processes(processes: &mut [ProcessInfo], sort: ProcessSort) {
    match sort {
        ProcessSort::Cpu => processes.sort_by(|a, b| {
            b.cpu_percent
                .total_cmp(&a.cpu_percent)
                .then_with(|| a.pid.cmp(&b.pid))
        }),
        ProcessSort::Memory => processes.sort_by(|a, b| {
            b.memory_bytes
                .cmp(&a.memory_bytes)
                .then_with(|| a.pid.cmp(&b.pid))
        }),
        ProcessSort::Pid => processes.sort_by_key(|p| p.pid),
        ProcessSort::Name => processes.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.pid.cmp(&b.pid))
        }),
    }
}

/// Minimal parent/child link for tree walks that do not need full snapshots
/// (e.g. closing a terminal session via a quick process table).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessLink {
    pub pid: u32,
    pub parent_pid: Option<u32>,
}

/// Returns all PIDs below `root_pid` in breadth-first order (root excluded).
///
/// Handles orphaned parent links and malformed self-cycles without looping.
/// `links` does not need to be sorted.
pub fn collect_descendant_pids(links: &[ProcessLink], root_pid: u32) -> Vec<u32> {
    let mut children: Vec<(u32, u32)> = links
        .iter()
        .filter_map(|link| link.parent_pid.map(|parent| (parent, link.pid)))
        .filter(|(parent, child)| parent != child)
        .collect();
    children.sort_unstable();

    let mut visited = vec![root_pid];
    let mut order = Vec::new();
    let mut frontier = vec![root_pid];
    while let Some(parent) = frontier.pop() {
        for &(_, child) in children.iter().filter(|(p, _)| *p == parent) {
            if !visited.contains(&child) {
                visited.push(child);
                order.push(child);
                frontier.push(child);
            }
        }
    }
    order
}

/// Returns all descendants of `root_pid` in breadth-first order (root excluded).
pub fn collect_descendants(processes: &[ProcessInfo], root_pid: u32) -> Vec<u32> {
    let links: Vec<ProcessLink> = processes
        .iter()
        .map(|p| ProcessLink {
            pid: p.pid,
            parent_pid: p.parent_pid,
        })
        .collect();
    collect_descendant_pids(&links, root_pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, parent: Option<u32>, name: &str, cpu: f32, mem: u64) -> ProcessInfo {
        ProcessInfo {
            pid,
            parent_pid: parent,
            name: name.to_string(),
            exe: None,
            cmd: None,
            cpu_percent: cpu,
            memory_bytes: mem,
            virtual_memory_bytes: 0,
            status: "Run".to_string(),
            start_time_secs: 0,
            run_time_secs: 0,
            disk: DiskUsage::default(),
            thread_count: None,
            handle_count: None,
            priority: None,
            user: None,
            gpu_percent: 0.0,
            gpu_dedicated_bytes: 0,
            gpu_shared_bytes: 0,
        }
    }

    #[test]
    fn descendants_are_collected_breadth_first() {
        let procs = vec![
            proc(1, None, "init", 0.0, 0),
            proc(10, Some(1), "shell", 0.0, 0),
            proc(11, Some(10), "child", 0.0, 0),
            proc(12, Some(1), "sibling", 0.0, 0),
            proc(13, Some(11), "grandchild", 0.0, 0),
            proc(99, None, "unrelated", 0.0, 0),
        ];
        let mut kids = collect_descendants(&procs, 1);
        kids.sort_unstable();
        assert_eq!(kids, vec![10, 11, 12, 13]);
        assert_eq!(collect_descendants(&procs, 10), vec![11, 13]);
        assert!(collect_descendants(&procs, 13).is_empty());
        assert!(collect_descendants(&procs, 99).is_empty());
        assert!(collect_descendants(&procs, 404).is_empty());
    }

    #[test]
    fn descendants_survive_cycles() {
        let procs = vec![
            proc(1, Some(2), "a", 0.0, 0),
            proc(2, Some(1), "b", 0.0, 0),
            proc(3, Some(3), "self", 0.0, 0),
        ];
        let mut kids = collect_descendants(&procs, 1);
        kids.sort_unstable();
        assert_eq!(kids, vec![2]);
        assert!(collect_descendants(&procs, 3).is_empty());
    }

    #[test]
    fn sorting_is_deterministic() {
        let mut procs = vec![
            proc(30, None, "beta", 5.0, 100),
            proc(10, None, "Alpha", 5.0, 300),
            proc(20, None, "gamma", 50.0, 50),
        ];
        sort_processes(&mut procs, ProcessSort::Cpu);
        let order: Vec<u32> = procs.iter().map(|p| p.pid).collect();
        assert_eq!(order, vec![20, 10, 30]);

        sort_processes(&mut procs, ProcessSort::Memory);
        let order: Vec<u32> = procs.iter().map(|p| p.pid).collect();
        assert_eq!(order, vec![10, 30, 20]);

        sort_processes(&mut procs, ProcessSort::Name);
        let order: Vec<u32> = procs.iter().map(|p| p.pid).collect();
        assert_eq!(order, vec![10, 30, 20]);

        sort_processes(&mut procs, ProcessSort::Pid);
        let order: Vec<u32> = procs.iter().map(|p| p.pid).collect();
        assert_eq!(order, vec![10, 20, 30]);
    }

    #[test]
    fn lightweight_links_support_tree_walks() {
        let links = vec![
            ProcessLink {
                pid: 100,
                parent_pid: None,
            },
            ProcessLink {
                pid: 101,
                parent_pid: Some(100),
            },
            ProcessLink {
                pid: 102,
                parent_pid: Some(101),
            },
            ProcessLink {
                pid: 103,
                parent_pid: Some(100),
            },
            ProcessLink {
                pid: 104,
                parent_pid: Some(999),
            },
        ];
        let mut kids = collect_descendant_pids(&links, 100);
        kids.sort_unstable();
        assert_eq!(kids, vec![101, 102, 103]);
        assert_eq!(collect_descendant_pids(&links, 999), vec![104]);
        assert!(collect_descendant_pids(&links, 104).is_empty());
    }

    #[test]
    fn external_shell_candidates_are_filtered_correctly() {
        let mk = |pid: u32, parent: Option<u32>, name: &str, cmd: Option<&str>| {
            let mut p = proc(pid, parent, name, 0.0, 0);
            p.cmd = cmd.map(str::to_string);
            p.user = Some("tester".to_string());
            p
        };
        let procs = vec![
            mk(10, None, "WindowsTerminal.exe", None),
            mk(11, Some(10), "OpenConsole.exe", None),
            mk(12, Some(11), "cmd.exe", Some("C:\\Windows\\system32\\cmd.exe")),
            mk(20, Some(10), "powershell.exe", Some("powershell.exe -NoLogo")),
            mk(30, Some(1), "cmd.exe", Some("cmd.exe /c echo build")),
            mk(31, Some(1), "powershell.exe", Some("powershell.exe -NoProfile -Command 1+1")),
            mk(40, None, "TermScope.exe", None),
            mk(41, Some(40), "powershell.exe", Some("C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe")),
            mk(42, Some(41), "cmd.exe", Some("cmd.exe")),
            mk(50, Some(1), "pwsh.exe", Some("pwsh.exe")),
            mk(51, Some(50), "cmd.exe", Some("cmd.exe")),
        ];
        // 40 is a managed shell root (e.g. a TermScope session), 50 is already mirrored.
        let found = find_external_shells(&procs, &[40, 50]);
        let pids: Vec<u32> = found.iter().map(|t| t.pid).collect();
        assert!(pids.contains(&12), "Windows Terminal cmd tab should be listed");
        assert!(pids.contains(&20), "interactive PowerShell should be listed");
        assert!(!pids.contains(&30), "one-shot cmd /c should be skipped");
        assert!(!pids.contains(&31), "powershell -Command should be skipped");
        assert!(!pids.contains(&41) && !pids.contains(&42), "managed session tree excluded");
        assert!(!pids.contains(&50) && !pids.contains(&51), "attached external tree excluded");

        let cmd_tab = found.iter().find(|t| t.pid == 12).expect("cmd tab");
        assert_eq!(cmd_tab.parent_pid, Some(10));
        assert_eq!(cmd_tab.parent_name.as_deref(), Some("WindowsTerminal.exe"));
        assert_eq!(cmd_tab.user.as_deref(), Some("tester"));
    }

    #[test]
    fn external_shell_listing_is_sorted() {
        let mk = |pid: u32, name: &str, cmd: &str| {
            let mut p = proc(pid, Some(1), name, 0.0, 0);
            p.cmd = Some(cmd.to_string());
            p
        };
        let procs = vec![
            mk(3, "pwsh.exe", "pwsh.exe"),
            mk(1, "cmd.exe", "cmd.exe"),
            mk(2, "powershell.exe", "powershell.exe"),
        ];
        let found = find_external_shells(&procs, &[]);
        let names: Vec<&str> = found.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["cmd.exe", "powershell.exe", "pwsh.exe"]);
    }

    #[test]
    fn process_sort_parse_is_case_insensitive() {
        assert_eq!(ProcessSort::parse("CPU"), Some(ProcessSort::Cpu));
        assert_eq!(ProcessSort::parse(" mem "), Some(ProcessSort::Memory));
        assert_eq!(ProcessSort::parse("memory"), Some(ProcessSort::Memory));
        assert_eq!(ProcessSort::parse("pid"), Some(ProcessSort::Pid));
        assert_eq!(ProcessSort::parse("nope"), None);
    }
}
