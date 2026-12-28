import { invoke } from '@tauri-apps/api/core';
import type {
  AppInfo,
  BroadcastResponse,
  CloseOutcome,
  ExternalTerminal,
  HistorySample,
  KillResponse,
  Snapshot,
  TerminalInfo,
  TerminalOutputResponse,
  TrimResponse,
  WorkspaceInput,
  WorkspaceLaunchResponse,
  WorkspaceProfile,
} from './types';

let appInfo: AppInfo | null = null;

export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export async function initAppInfo(): Promise<AppInfo> {
  if (isTauri()) {
    appInfo = await invoke<AppInfo>('app_info');
    return appInfo;
  }
  // Browser dev fallback: token comes from the Vite dev plugin
  // (TERMSCOPE_TOKEN env) or from a previously stored value.
  let token = localStorage.getItem('termscope_token') ?? '';
  try {
    const response = await fetch('/__dev_config');
    if (response.ok) {
      const dev = (await response.json()) as { token?: string };
      if (dev.token) token = dev.token;
    }
  } catch {
    // not running under the Vite dev server; keep stored token
  }
  if (token) localStorage.setItem('termscope_token', token);
  appInfo = {
    version: 'dev',
    api_base: '',
    token,
    port: 0,
    elevated: false,
    autostart: false,
    api_bound: true,
    minimized: false,
    config_path: '',
    default_shell: 'cmd.exe',
  };
  return appInfo;
}

export function getAppInfo(): AppInfo {
  if (!appInfo) throw new Error('app info is not loaded yet');
  return appInfo;
}

function wsBase(path: string, token: string): string {
  const info = getAppInfo();
  const separator = path.includes('?') ? '&' : '?';
  if (info.api_base) {
    return `${info.api_base.replace(/^http/, 'ws')}${path}${separator}token=${encodeURIComponent(token)}`;
  }
  const protocol = window.location.protocol === 'https:' ? 'wss' : 'ws';
  return `${protocol}://${window.location.host}${path}${separator}token=${encodeURIComponent(token)}`;
}

export class ApiError extends Error {
  code: string;
  status: number;
  constructor(message: string, code: string, status: number) {
    super(message);
    this.name = 'ApiError';
    this.code = code;
    this.status = status;
  }
}

export async function api<T>(
  path: string,
  options: { method?: string; body?: unknown } = {},
): Promise<T> {
  const info = getAppInfo();
  const headers: Record<string, string> = { Authorization: `Bearer ${info.token}` };
  let body: string | undefined;
  if (options.body !== undefined) {
    headers['Content-Type'] = 'application/json';
    body = JSON.stringify(options.body);
  }
  const response = await fetch(`${info.api_base}${path}`, {
    method: options.method ?? 'GET',
    headers,
    body,
  });
  if (!response.ok) {
    let message = `HTTP ${response.status}`;
    let code = 'http_error';
    try {
      const payload = (await response.json()) as { error?: { message?: string; code?: string } };
      if (payload.error?.message) message = payload.error.message;
      if (payload.error?.code) code = payload.error.code;
    } catch {
      // keep default message
    }
    throw new ApiError(message, code, response.status);
  }
  return (await response.json()) as T;
}

export const apiGetSnapshot = () => api<Snapshot>('/api/snapshot');
export const apiGetHistory = () => api<HistorySample[]>('/api/history');

export const apiKillProcess = (pid: number, tree: boolean) =>
  api<KillResponse>(`/api/processes/${pid}/kill`, { method: 'POST', body: { tree } });

export const apiTrimProcess = (pid: number) =>
  api<TrimResponse>(`/api/processes/${pid}/trim`, { method: 'POST' });

export const apiListTerminals = () =>
  api<{ terminals: TerminalInfo[]; external: ExternalTerminal[] }>('/api/terminals');

export const apiAttachExternal = (pid: number) =>
  api<TerminalInfo>('/api/terminals/attach', { method: 'POST', body: { pid } });

export const apiCreateTerminal = (config: {
  shell?: string;
  args?: string[];
  cwd?: string;
  title?: string;
  cols?: number;
  rows?: number;
  headless?: boolean;
}) => api<TerminalInfo>('/api/terminals', { method: 'POST', body: config });

export const apiCloseTerminal = (id: string) =>
  api<CloseOutcome>(`/api/terminals/${encodeURIComponent(id)}`, { method: 'DELETE' });

export const apiTerminalOutput = (id: string, since = 0, maxBytes = 65536) =>
  api<TerminalOutputResponse>(`/api/terminals/${encodeURIComponent(id)}/output?since=${since}&max_bytes=${maxBytes}`);

export const apiTerminalInput = (id: string, data: string) =>
  api<{ ok: boolean; id: string }>(`/api/terminals/${encodeURIComponent(id)}/input`, {
    method: 'POST',
    body: { data },
  });

export const apiBroadcastInput = (ids: string[], data: string) =>
  api<BroadcastResponse>('/api/terminals/broadcast', { method: 'POST', body: { ids, data } });

export const apiListWorkspaces = () => api<WorkspaceProfile[]>('/api/workspaces');

export const apiCreateWorkspace = (input: WorkspaceInput) =>
  api<WorkspaceProfile>('/api/workspaces', { method: 'POST', body: input });

export const apiUpdateWorkspace = (id: string, input: WorkspaceInput) =>
  api<WorkspaceProfile>(`/api/workspaces/${encodeURIComponent(id)}`, { method: 'PUT', body: input });

export const apiDeleteWorkspace = (id: string) =>
  api<{ removed: boolean }>(`/api/workspaces/${encodeURIComponent(id)}`, { method: 'DELETE' });

export const apiLaunchWorkspace = (id: string) =>
  api<WorkspaceLaunchResponse>(`/api/workspaces/${encodeURIComponent(id)}/launch`, {
    method: 'POST',
    body: {},
  });

export function wsSnapshot(): WebSocket {
  return new WebSocket(wsBase('/api/stream', getAppInfo().token));
}

export function wsTerminal(id: string): WebSocket {
  return new WebSocket(wsBase(`/api/terminals/${encodeURIComponent(id)}/stream`, getAppInfo().token));
}

export async function setAutostart(enabled: boolean): Promise<boolean> {
  return invoke<boolean>('set_autostart', { enabled });
}

/** Opens another TermScope window backed by the same backend (browser dev: new tab). */
export async function openNewWindow(): Promise<void> {
  if (isTauri()) {
    await invoke<string>('new_window');
  } else {
    window.open(window.location.href, '_blank', 'noopener');
  }
}
