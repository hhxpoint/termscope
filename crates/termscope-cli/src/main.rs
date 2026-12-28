//! TermScope CLI: one-shot snapshots, live top, safe kill/trim and the daemon.

use std::io::{IsTerminal, Write};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use serde_json::json;
use termscope_core::{
    collect_descendants, sort_processes, KillDenyReason, KillDenied, ProcessInfo, ProcessSort,
    SafetyPolicy, Snapshot,
};
use termscope_daemon::{generate_token, serve, spawn_collector, AppState, CollectorConfig};
use termscope_sys::{Monitor, SysError};

#[derive(Parser)]
#[command(
    name = "termscope-cli",
    version,
    about = "TermScope CLI - terminal & process cockpit for Windows"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List processes from a single snapshot
    Ps(PsArgs),
    /// Show machine-wide metrics (CPU, memory, disks, network)
    Sys(SysArgs),
    /// Live-updating process table (Ctrl-C to quit)
    Top(TopArgs),
    /// Terminate a process, optionally with its whole descendant tree
    Kill(KillArgs),
    /// Ask Windows to empty a process working set (trim memory)
    Trim(TrimArgs),
    /// Run the local HTTP/WebSocket daemon
    Serve(ServeArgs),
    /// Inspect or toggle the "start with Windows" Run-key entry
    Autostart(AutostartArgs),
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum SortArg {
    Cpu,
    Mem,
    Pid,
    Name,
}

impl From<SortArg> for ProcessSort {
    fn from(value: SortArg) -> Self {
        match value {
            SortArg::Cpu => ProcessSort::Cpu,
            SortArg::Mem => ProcessSort::Memory,
            SortArg::Pid => ProcessSort::Pid,
            SortArg::Name => ProcessSort::Name,
        }
    }
}

#[derive(Args)]
struct PsArgs {
    /// Sort order
    #[arg(long, value_enum, default_value_t = SortArg::Cpu)]
    sort: SortArg,
    /// Maximum rows to print (0 = all)
    #[arg(short, long, default_value_t = 20)]
    limit: usize,
    /// Case-insensitive name substring, or an exact PID
    #[arg(short, long)]
    filter: Option<String>,
    /// Print the process array as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct SysArgs {
    /// Print the system overview as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct TopArgs {
    /// Sort order
    #[arg(long, value_enum, default_value_t = SortArg::Cpu)]
    sort: SortArg,
    /// Maximum rows to print
    #[arg(short, long, default_value_t = 15)]
    limit: usize,
    /// Case-insensitive name substring, or an exact PID
    #[arg(short, long)]
    filter: Option<String>,
    /// Refresh interval in milliseconds
    #[arg(long, default_value_t = 1000)]
    interval_ms: u64,
}

#[derive(Args)]
struct KillArgs {
    /// PID of the process to terminate
    pid: u32,
    /// Also terminate all descendant processes (children killed first)
    #[arg(long)]
    tree: bool,
    /// Do not ask for confirmation
    #[arg(short = 'y', long)]
    yes: bool,
    /// Print the outcome as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct TrimArgs {
    /// PID of the process whose working set should be trimmed
    pid: u32,
    /// Print the outcome as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct ServeArgs {
    /// Port to bind on 127.0.0.1
    #[arg(long, default_value_t = 47921)]
    port: u16,
    /// Sampling interval in milliseconds (minimum 200)
    #[arg(long, default_value_t = 1000)]
    interval_ms: u64,
    /// History ring capacity in samples
    #[arg(long, default_value_t = 900)]
    history: usize,
    /// Bearer token; a random one is generated when omitted
    #[arg(long)]
    token: Option<String>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum AutostartAction {
    Status,
    Enable,
    Disable,
}

#[derive(Args)]
struct AutostartArgs {
    /// What to do with the HKCU Run entry
    #[arg(value_enum, default_value_t = AutostartAction::Status)]
    action: AutostartAction,
    /// Extra startup argument stored after the executable path (repeatable)
    #[arg(long = "arg", allow_hyphen_values = true)]
    args: Vec<String>,
}

fn main() -> Result<()> {
    if let Some(pid) = console_bridge_target() {
        std::process::exit(termscope_sys::run_console_bridge(pid));
    }
    let cli = Cli::parse();
    match cli.command {
        Command::Ps(args) => run_ps(args),
        Command::Sys(args) => run_sys(args),
        Command::Top(args) => run_top(args),
        Command::Kill(args) => run_kill(args),
        Command::Trim(args) => run_trim(args),
        Command::Serve(args) => run_serve(args),
        Command::Autostart(args) => run_autostart(args),
    }
}

fn run_autostart(args: AutostartArgs) -> Result<()> {
    match args.action {
        AutostartAction::Status => match termscope_sys::autostart::read_command() {
            Some(command) => {
                println!("autostart: enabled");
                println!("command  : {command}");
            }
            None => println!("autostart: disabled"),
        },
        AutostartAction::Enable => {
            let exe = std::env::current_exe().context("resolve current executable")?;
            let extra: Vec<&str> = args.args.iter().map(String::as_str).collect();
            let command = termscope_sys::autostart::enable(&exe, &extra).map_err(|err| anyhow!(err))?;
            println!("autostart: enabled");
            println!("command  : {command}");
        }
        AutostartAction::Disable => {
            termscope_sys::autostart::disable().map_err(|err| anyhow!(err))?;
            println!("autostart: disabled");
        }
    }
    Ok(())
}

/// Hidden helper mode used by the terminal manager's external-terminal bridge.
fn console_bridge_target() -> Option<u32> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--console-bridge") {
        return Some(args.next().and_then(|value| value.parse().ok()).unwrap_or(0));
    }
    None
}

fn take_snapshot() -> Snapshot {
    Monitor::new().sample()
}

fn filter_processes(
    processes: &[ProcessInfo],
    sort: ProcessSort,
    limit: usize,
    filter: Option<&str>,
) -> Vec<ProcessInfo> {
    let needle = filter
        .map(|raw| raw.trim().to_ascii_lowercase())
        .filter(|raw| !raw.is_empty());
    let mut list: Vec<ProcessInfo> = processes
        .iter()
        .filter(|p| match &needle {
            None => true,
            Some(needle) => {
                p.name.to_ascii_lowercase().contains(needle) || p.pid.to_string() == *needle
            }
        })
        .cloned()
        .collect();
    sort_processes(&mut list, sort);
    if limit > 0 {
        list.truncate(limit);
    }
    list
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('~');
        out
    }
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[0])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn human_uptime(total_secs: u64) -> String {
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let minutes = (total_secs % 3_600) / 60;
    let seconds = total_secs % 60;
    if days > 0 {
        format!("{days}d {hours}h {minutes}m")
    } else if hours > 0 {
        format!("{hours}h {minutes}m {seconds}s")
    } else {
        format!("{minutes}m {seconds}s")
    }
}

fn percent_of(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 * 100.0 / whole as f64
    }
}

fn print_process_table(processes: &[ProcessInfo]) {
    println!("    PID    PPID   CPU%   MEM(MiB)   GPU%  STATUS     NAME");
    for p in processes {
        let ppid = p
            .parent_pid
            .map(|value| value.to_string())
            .unwrap_or_else(|| "-".to_string());
        let mem_mib = p.memory_bytes as f64 / (1024.0 * 1024.0);
        println!(
            "{:>7} {:>7} {:>6.1} {:>10.1} {:>6.1}  {:<10} {}",
            p.pid,
            ppid,
            p.cpu_percent,
            mem_mib,
            p.gpu_percent,
            truncate(&p.status, 10),
            truncate(&p.name, 44)
        );
    }
}

fn run_ps(args: PsArgs) -> Result<()> {
    let snapshot = take_snapshot();
    let list = filter_processes(
        &snapshot.processes,
        args.sort.into(),
        args.limit,
        args.filter.as_deref(),
    );
    if args.json {
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    println!(
        "TermScope sample #{} - {} processes total, showing {}",
        snapshot.seq,
        snapshot.processes.len(),
        list.len()
    );
    print_process_table(&list);
    Ok(())
}

fn run_sys(args: SysArgs) -> Result<()> {
    let snapshot = take_snapshot();
    if args.json {
        println!("{}", serde_json::to_string_pretty(&snapshot.system)?);
        return Ok(());
    }
    let s = &snapshot.system;
    println!(
        "Host      : {} ({})",
        s.hostname.as_deref().unwrap_or("?"),
        s.os_version.as_deref().unwrap_or("?")
    );
    println!(
        "CPU       : {:.1}% across {} logical cores",
        s.cpu_percent, s.cpu_count
    );
    let cores: Vec<String> = s
        .per_core_percent
        .iter()
        .map(|value| format!("{value:.0}%"))
        .collect();
    if !cores.is_empty() {
        println!("Per core  : {}", cores.join(" "));
    }
    println!(
        "Memory    : {} / {} ({:.1}%) - {} available",
        human_bytes(s.mem_used_bytes),
        human_bytes(s.mem_total_bytes),
        percent_of(s.mem_used_bytes, s.mem_total_bytes),
        human_bytes(s.mem_available_bytes)
    );
    println!(
        "Swap      : {} / {}",
        human_bytes(s.swap_used_bytes),
        human_bytes(s.swap_total_bytes)
    );
    println!("Uptime    : {}", human_uptime(s.uptime_secs));
    println!("Processes : {}", s.process_count);
    if !s.gpus.is_empty() {
        println!("
GPUs:");
        for gpu in &s.gpus {
            println!(
                "  [{}] {} ({}) - {:.1}%  VRAM {} used / {} total  shared {} used",
                gpu.index,
                gpu.name,
                gpu.vendor,
                gpu.utilization_percent,
                human_bytes(gpu.dedicated_used_bytes),
                human_bytes(gpu.dedicated_video_memory_bytes),
                human_bytes(gpu.shared_used_bytes)
            );
            if !gpu.engines.is_empty() {
                let engines: Vec<String> = gpu
                    .engines
                    .iter()
                    .map(|engine| format!("{} {:.0}%", engine.name, engine.utilization_percent))
                    .collect();
                println!("       engines: {}", engines.join("  "));
            }
        }
    }

    if !s.disks.is_empty() {
        println!("\nDisks:");
        for d in &s.disks {
            println!(
                "  {:<6} {:<28} {:>9} free / {:>9}  {} [{}]{}",
                d.mount_point,
                truncate(&d.name, 28),
                human_bytes(d.available_bytes),
                human_bytes(d.total_bytes),
                d.file_system,
                d.kind,
                if d.removable { " (removable)" } else { "" }
            );
        }
    }
    if !s.networks.is_empty() {
        println!("\nNetwork (cumulative):");
        for n in &s.networks {
            println!(
                "  {:<24} rx {:>10}  tx {:>10}",
                truncate(&n.interface, 24),
                human_bytes(n.total_received_bytes),
                human_bytes(n.total_transmitted_bytes)
            );
        }
    }
    Ok(())
}

fn run_top(args: TopArgs) -> Result<()> {
    if !std::io::stdout().is_terminal() {
        bail!("`termscope top` needs an interactive terminal; use `termscope ps` for one-shot output");
    }
    let interval = Duration::from_millis(args.interval_ms.max(200));
    let mut monitor = Monitor::new();
    loop {
        let snapshot = monitor.sample();
        let list = filter_processes(
            &snapshot.processes,
            args.sort.into(),
            args.limit,
            args.filter.as_deref(),
        );
        let s = &snapshot.system;
        // Clear screen + move cursor home (ANSI, supported by Windows Terminal).
        print!("\x1b[2J\x1b[H");
        println!(
            "TermScope top - sample #{} - CPU {:.1}%  MEM {:.1}% ({} / {})  Procs {}",
            snapshot.seq,
            s.cpu_percent,
            percent_of(s.mem_used_bytes, s.mem_total_bytes),
            human_bytes(s.mem_used_bytes),
            human_bytes(s.mem_total_bytes),
            s.process_count
        );
        println!();
        print_process_table(&list);
        println!("\nCtrl-C to quit. Interval {} ms.", interval.as_millis());
        let _ = std::io::stdout().flush();
        std::thread::sleep(interval);
    }
}

enum TargetVerdict {
    Allowed,
    Denied(KillDenied),
    Gone,
    Error(SysError),
}

fn assess_target(policy: &SafetyPolicy, self_pid: u32, info: &ProcessInfo) -> TargetVerdict {
    let critical = if info.pid == 0 || info.pid == 4 || info.pid == self_pid {
        false
    } else {
        match termscope_sys::is_critical(info.pid) {
            Ok(flag) => flag,
            Err(SysError::NotFound(_)) => return TargetVerdict::Gone,
            Err(SysError::AccessDenied(_)) => {
                return TargetVerdict::Denied(KillDenied {
                    pid: info.pid,
                    name: info.name.clone(),
                    reason: KillDenyReason::NotAccessible,
                })
            }
            Err(other) => return TargetVerdict::Error(other),
        }
    };
    match policy.check_kill(info.pid, &info.name, critical, self_pid) {
        Ok(()) => TargetVerdict::Allowed,
        Err(denied) => TargetVerdict::Denied(denied),
    }
}

fn run_kill(args: KillArgs) -> Result<()> {
    let snapshot = take_snapshot();
    let root = snapshot.find(args.pid).cloned().ok_or_else(|| {
        anyhow!(
            "pid {} is not in the current snapshot (use `termscope ps` to find it)",
            args.pid
        )
    })?;

    let mut targets: Vec<ProcessInfo> = vec![root];
    if args.tree {
        for child_pid in collect_descendants(&snapshot.processes, args.pid) {
            if let Some(info) = snapshot.find(child_pid) {
                targets.push(info.clone());
            }
        }
    }

    let policy = SafetyPolicy::windows_default();
    let self_pid = std::process::id();
    let mut allowed: Vec<&ProcessInfo> = Vec::with_capacity(targets.len());
    let mut skipped: Vec<(u32, String, KillDenyReason)> = Vec::new();
    for info in &targets {
        match assess_target(&policy, self_pid, info) {
            TargetVerdict::Allowed => allowed.push(info),
            TargetVerdict::Denied(denied) => {
                if info.pid == args.pid {
                    bail!("{denied}");
                }
                skipped.push((info.pid, info.name.clone(), denied.reason));
            }
            TargetVerdict::Gone => {}
            TargetVerdict::Error(err) => return Err(err.into()),
        }
    }

    if !args.yes {
        if !std::io::stdin().is_terminal() {
            bail!("refusing to terminate without --yes in a non-interactive session");
        }
        println!("Will terminate:");
        for info in &allowed {
            println!("  pid {:>6}  {}", info.pid, info.name);
        }
        for (pid, name, reason) in &skipped {
            println!("  [skip] pid {pid} {name}: {reason}");
        }
        print!("Proceed? [y/N] ");
        std::io::stdout().flush().ok();
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            println!("Aborted.");
            return Ok(());
        }
    }

    // Children before parents so nothing gets orphaned or respawned.
    let mut killed: Vec<u32> = Vec::new();
    let mut failed: Vec<(u32, String, String)> = Vec::new();
    for info in allowed.iter().rev() {
        match termscope_sys::terminate_process(info.pid, Some(info.start_time_secs)) {
            Ok(()) => killed.push(info.pid),
            Err(err) => failed.push((info.pid, info.name.clone(), err.to_string())),
        }
    }

    if args.json {
        let body = json!({
            "root_pid": args.pid,
            "tree": args.tree,
            "killed": killed,
            "failed": failed
                .iter()
                .map(|(pid, name, error)| json!({"pid": pid, "name": name, "error": error}))
                .collect::<Vec<_>>(),
            "skipped": skipped
                .iter()
                .map(|(pid, name, reason)| json!({"pid": pid, "name": name, "reason": reason}))
                .collect::<Vec<_>>(),
        });
        println!("{}", serde_json::to_string_pretty(&body)?);
    } else {
        if !killed.is_empty() {
            let ids: Vec<String> = killed.iter().map(u32::to_string).collect();
            println!("Terminated: {}", ids.join(", "));
        }
        for (pid, name, reason) in &skipped {
            eprintln!("Skipped pid {pid} ({name}): {reason}");
        }
        for (pid, name, error) in &failed {
            eprintln!("Failed pid {pid} ({name}): {error}");
        }
    }

    if failed.iter().any(|(pid, _, _)| *pid == args.pid) || killed.is_empty() {
        bail!("failed to terminate pid {}", args.pid);
    }
    Ok(())
}

fn run_trim(args: TrimArgs) -> Result<()> {
    let snapshot = take_snapshot();
    let info = snapshot.find(args.pid).cloned().ok_or_else(|| {
        anyhow!(
            "pid {} is not in the current snapshot (use `termscope ps` to find it)",
            args.pid
        )
    })?;

    let policy = SafetyPolicy::windows_default();
    let self_pid = std::process::id();
    match assess_target(&policy, self_pid, &info) {
        TargetVerdict::Allowed => {}
        TargetVerdict::Denied(denied) => bail!("{denied}"),
        TargetVerdict::Gone => bail!("pid {} already exited", args.pid),
        TargetVerdict::Error(err) => return Err(err.into()),
    }

    let result = termscope_sys::trim_working_set(args.pid)?;
    let freed = result.before_bytes.saturating_sub(result.after_bytes);
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "pid": args.pid,
                "name": info.name,
                "before_bytes": result.before_bytes,
                "after_bytes": result.after_bytes,
                "freed_bytes": freed,
            }))?
        );
    } else {
        println!(
            "Trimmed pid {} ({}): {} -> {} (released {})",
            args.pid,
            info.name,
            human_bytes(result.before_bytes),
            human_bytes(result.after_bytes),
            human_bytes(freed)
        );
    }
    Ok(())
}

fn run_serve(args: ServeArgs) -> Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .try_init();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("build tokio runtime")?;
    runtime.block_on(serve_async(args))
}

async fn serve_async(args: ServeArgs) -> Result<()> {
    let token = args.token.unwrap_or_else(generate_token);
    if token.trim().is_empty() {
        bail!("--token must not be empty");
    }
    let interval_ms = args.interval_ms.max(200);
    let config = CollectorConfig {
        interval: Duration::from_millis(interval_ms),
        history_capacity: args.history,
    };
    let collector = spawn_collector(config).context("spawn collector thread")?;
    let state = AppState::new(token.clone(), &collector, interval_ms);

    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], args.port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("bind http://{addr}"))?;
    println!("TermScope daemon listening on http://{addr}");
    println!("  token: {token}");
    println!("  try  : curl -s -H \"Authorization: Bearer {token}\" http://{addr}/api/health");

    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
        tracing::info!("shutdown signal received");
    };
    serve(listener, state, shutdown)
        .await
        .context("serve HTTP API")?;

    collector.stop();
    Ok(())
}
