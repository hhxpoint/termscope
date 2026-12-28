export interface DiskUsage {
  read_bytes: number;
  written_bytes: number;
  total_read_bytes: number;
  total_written_bytes: number;
}

export interface ProcessInfo {
  pid: number;
  parent_pid: number | null;
  name: string;
  exe: string | null;
  cmd: string | null;
  cpu_percent: number;
  memory_bytes: number;
  virtual_memory_bytes: number;
  status: string;
  start_time_secs: number;
  run_time_secs: number;
  disk: DiskUsage;
  thread_count: number | null;
  handle_count: number | null;
  priority: string | null;
  user: string | null;
  gpu_percent: number;
  gpu_dedicated_bytes: number;
  gpu_shared_bytes: number;
}

export interface GpuEngineInfo {
  name: string;
  utilization_percent: number;
}

export interface GpuInfo {
  index: number;
  name: string;
  vendor: string;
  vendor_id: number;
  device_id: number;
  luid: string;
  dedicated_video_memory_bytes: number;
  shared_system_memory_bytes: number;
  dedicated_system_memory_bytes: number;
  utilization_percent: number;
  dedicated_used_bytes: number;
  shared_used_bytes: number;
  total_committed_bytes: number;
  engines: GpuEngineInfo[];
}

export interface DiskInfo {
  name: string;
  mount_point: string;
  file_system: string;
  kind: string;
  total_bytes: number;
  available_bytes: number;
  removable: boolean;
}

export interface NetworkInfo {
  interface: string;
  received_bytes: number;
  transmitted_bytes: number;
  total_received_bytes: number;
  total_transmitted_bytes: number;
}

export interface SystemOverview {
  hostname: string | null;
  os_version: string | null;
  cpu_percent: number;
  per_core_percent: number[];
  cpu_count: number;
  mem_total_bytes: number;
  mem_used_bytes: number;
  mem_available_bytes: number;
  swap_total_bytes: number;
  swap_used_bytes: number;
  uptime_secs: number;
  process_count: number;
  disks: DiskInfo[];
  networks: NetworkInfo[];
  gpus: GpuInfo[];
}

export interface Snapshot {
  schema_version: number;
  seq: number;
  taken_at_ms: number;
  system: SystemOverview;
  processes: ProcessInfo[];
}

export interface HistorySample {
  seq: number;
  taken_at_ms: number;
  cpu_percent: number;
  mem_used_bytes: number;
  mem_total_bytes: number;
  process_count: number;
  gpu_percent: number;
  gpu_mem_percent: number;
}

export interface WorkspaceSessionSpec {
  shell?: string | null;
  args?: string[] | null;
  cwd?: string | null;
  title?: string | null;
  command?: string | null;
}

export interface WorkspaceInput {
  name: string;
  description: string;
  color: string;
  sessions: WorkspaceSessionSpec[];
}

export interface WorkspaceProfile extends WorkspaceInput {
  id: string;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface WorkspaceLaunchResponse {
  profile_id: string;
  created: TerminalInfo[];
  failed: { title: string; error: string }[];
}

export interface BroadcastResponse {
  delivered: string[];
  failed: { id: string; error: string }[];
}

export interface KillResponse {
  root_pid: number;
  tree: boolean;
  killed: number[];
  failed: { pid: number; name: string; error: string }[];
  skipped: { pid: number; name: string; reason: string }[];
}

export interface TrimResponse {
  pid: number;
  name: string;
  before_bytes: number;
  after_bytes: number;
  freed_bytes: number;
}

export type TerminalStatus = 'running' | 'exited';
export type TerminalKind = 'conpty' | 'external';

export interface TerminalInfo {
  id: string;
  title: string;
  shell: string;
  cwd: string | null;
  created_at_ms: number;
  pid: number | null;
  cols: number;
  rows: number;
  status: TerminalStatus;
  exit_code: number | null;
  bytes_out: number;
  kind: TerminalKind;
}

/** Interactive shell running outside TermScope that can be mirrored in. */
export interface ExternalTerminal {
  pid: number;
  name: string;
  parent_pid: number | null;
  parent_name: string | null;
  cmd: string | null;
  user: string | null;
  run_time_secs: number;
}

export interface CloseOutcome {
  id: string;
  killed: number[];
  failed: string[];
  removed: boolean;
}

export interface AppInfo {
  version: string;
  api_base: string;
  token: string;
  port: number;
  elevated: boolean;
  autostart: boolean;
  api_bound: boolean;
  minimized: boolean;
  config_path: string;
  default_shell: string;
}

export type TerminalWsFrame =
  | { type: 'info'; info: TerminalInfo }
  | { type: 'output'; start_offset: number; end_offset: number; truncated: boolean; data_base64: string }
  | { type: 'synced'; cursor: number }
  | { type: 'exit'; exit_code: number | null };

export interface TerminalOutputResponse {
  id: string;
  status: TerminalInfo['status'];
  exit_code: number | null;
  start_offset: number;
  next_offset: number;
  total_written: number;
  oldest_offset: number;
  truncated: boolean;
  data_base64: string;
  text: string;
}
