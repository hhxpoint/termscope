import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { apiCreateTerminal, apiGetHistory, apiGetSnapshot, apiLaunchWorkspace, apiListTerminals, apiListWorkspaces, initAppInfo, isTauri, openNewWindow, wsSnapshot } from './api';
import type { AppInfo, ExternalTerminal, HistorySample, Snapshot, TerminalInfo, WorkspaceLaunchResponse, WorkspaceProfile } from './types';
import { loadAlertEvents, loadAlertRules, saveAlertEvents, saveAlertRules, useAlertEngine, type AlertRule } from './alerts';
import { Sidebar } from './components/Sidebar';
import { ConfirmDialog, type ConfirmRequest } from './components/Modal';
import { Toasts, type ToastItem, type ToastKind } from './components/Toasts';
import { CommandPalette } from './components/CommandPalette';
import { IconCommand, IconPlus, IconSun } from './components/Icons';
import { Overview } from './views/Overview';
import { Insights } from './views/Insights';
import { Processes } from './views/Processes';
import { Terminals } from './views/Terminals';
import { Settings } from './views/Settings';

export type ViewKey = 'overview' | 'insights' | 'processes' | 'terminals' | 'settings';
const VIEW_KEYS: ViewKey[] = ['overview', 'insights', 'processes', 'terminals', 'settings'];
const VIEW_TITLES: Record<ViewKey, string> = { overview: '总览驾驶舱', insights: '资源洞察与告警', processes: '进程治理', terminals: '多终端协同', settings: '设置中心' };
const THEME_KEY = 'termscope_theme_v1';

function viewFromHash(): ViewKey {
  const hash = window.location.hash.replace(/^#\/?/, '');
  return (VIEW_KEYS as string[]).includes(hash) ? (hash as ViewKey) : 'overview';
}

export interface HistoryPoint {
  cpu: number;
  mem: number;
  gpu: number;
  gpuMem: number;
  time: number;
}

const HISTORY_LIMIT = 300;

function pointFromHistory(sample: HistorySample): HistoryPoint {
  return {
    cpu: sample.cpu_percent,
    mem: sample.mem_total_bytes > 0 ? (sample.mem_used_bytes / sample.mem_total_bytes) * 100 : 0,
    gpu: sample.gpu_percent ?? 0,
    gpuMem: sample.gpu_mem_percent ?? 0,
    time: sample.taken_at_ms,
  };
}

function pointFromSnapshot(snapshot: Snapshot): HistoryPoint {
  const { system } = snapshot;
  return {
    cpu: system.cpu_percent,
    mem: system.mem_total_bytes > 0 ? (system.mem_used_bytes / system.mem_total_bytes) * 100 : 0,
    gpu: system.gpus.reduce((max, gpu) => Math.max(max, gpu.utilization_percent), 0),
    gpuMem: system.gpus.reduce((max, gpu) => Math.max(max, system_gpus_vram_pct(gpu.dedicated_used_bytes, gpu.dedicated_video_memory_bytes)), 0),
    time: snapshot.taken_at_ms,
  };
}

function system_gpus_vram_pct(used: number, total: number): number {
  return total > 0 ? (used / total) * 100 : 0;
}

export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [bootError, setBootError] = useState<string | null>(null);
  const [view, setView] = useState<ViewKey>(viewFromHash);
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [history, setHistory] = useState<HistoryPoint[]>([]);
  const [live, setLive] = useState(false);
  const [terminals, setTerminals] = useState<TerminalInfo[]>([]);
  const [externalTerminals, setExternalTerminals] = useState<ExternalTerminal[]>([]);
  const [activeTerminalId, setActiveTerminalId] = useState<string | null>(null);
  const [requestedSession, setRequestedSession] = useState<{ ids: string[]; nonce: number } | null>(null);
  const [freshIds, setFreshIds] = useState<Record<string, true>>({});
  const [workspaces, setWorkspaces] = useState<WorkspaceProfile[]>([]);
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const [confirm, setConfirm] = useState<ConfirmRequest | null>(null);
  const [processJump, setProcessJump] = useState<{ filter: string; nonce: number } | null>(null);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [theme, setTheme] = useState<'ember' | 'paper'>(() => localStorage.getItem(THEME_KEY) === 'paper' ? 'paper' : 'ember');
  const [rules, setRules] = useState<AlertRule[]>(loadAlertRules);
  const [alertEvents, setAlertEvents] = useState(loadAlertEvents);
  const toastSeq = useRef(0);

  const navigate = useCallback((next: ViewKey) => {
    setView(next);
    if (window.location.hash !== `#${next}`) window.location.hash = next;
  }, []);

  const pushToast = useCallback((message: string, kind: ToastKind = 'info') => {
    toastSeq.current += 1;
    const id = toastSeq.current;
    setToasts((previous) => [...previous.slice(-3), { id, kind, message }]);
    window.setTimeout(() => setToasts((previous) => previous.filter((item) => item.id !== id)), 5000);
  }, []);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    localStorage.setItem(THEME_KEY, theme);
  }, [theme]);

  useEffect(() => {
    const onHashChange = () => setView(viewFromHash());
    const onStorage = (event: StorageEvent) => {
      if (event.key === THEME_KEY && (event.newValue === 'paper' || event.newValue === 'ember')) setTheme(event.newValue);
      if (event.key === 'termscope_alert_rules_v1') setRules(loadAlertRules());
    };
    const onKey = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        setPaletteOpen((open) => !open);
      }
    };
    window.addEventListener('hashchange', onHashChange);
    window.addEventListener('storage', onStorage);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('hashchange', onHashChange);
      window.removeEventListener('storage', onStorage);
      window.removeEventListener('keydown', onKey);
    };
  }, []);

  const refreshTerminals = useCallback(async () => {
    try {
      const response = await apiListTerminals();
      setTerminals(response.terminals);
      setExternalTerminals(response.external ?? []);
      setActiveTerminalId((current) => current && response.terminals.some((t) => t.id === current) ? current : response.terminals[0]?.id ?? null);
    } catch {
      // transient API error; polling will retry
    }
  }, []);

  const refreshWorkspaces = useCallback(async () => {
    try {
      setWorkspaces(await apiListWorkspaces());
    } catch {
      // non-fatal: endpoint available after backend restart
    }
  }, []);

  const updateTerminal = useCallback((updated: TerminalInfo) => {
    setTerminals((previous) => previous.some((t) => t.id === updated.id) ? previous.map((t) => t.id === updated.id ? updated : t) : previous);
  }, []);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const appInfo = await initAppInfo();
        if (cancelled) return;
        if (isTauri() && !appInfo.api_bound) {
          throw new Error(`本地 API 端口 ${appInfo.port} 未被 TermScope 占用（可能已被其他程序使用）。请释放该端口后重新启动。`);
        }
        setInfo(appInfo);
        const [snap, hist, terms, ws] = await Promise.all([
          apiGetSnapshot().catch(() => null),
          apiGetHistory().catch(() => [] as HistorySample[]),
          apiListTerminals().catch(() => ({ terminals: [] as TerminalInfo[], external: [] as ExternalTerminal[] })),
          apiListWorkspaces().catch(() => [] as WorkspaceProfile[]),
        ]);
        if (cancelled) return;
        if (snap) setSnapshot(snap);
        if (hist.length > 0) setHistory(hist.map(pointFromHistory).slice(-HISTORY_LIMIT));
        setTerminals(terms.terminals);
        setExternalTerminals(terms.external ?? []);
        setActiveTerminalId(terms.terminals[0]?.id ?? null);
        setWorkspaces(ws);
      } catch (err) {
        if (!cancelled) setBootError(err instanceof Error ? err.message : String(err));
      }
    })();
    return () => { cancelled = true; };
  }, []);

  useEffect(() => {
    if (!info) return;
    let socket: WebSocket | null = null;
    let closed = false;
    let retry: number | undefined;
    const connect = () => {
      socket = wsSnapshot();
      socket.onopen = () => setLive(true);
      socket.onmessage = (event) => {
        try {
          const next = JSON.parse(String(event.data)) as Snapshot;
          setSnapshot(next);
          setHistory((previous) => {
            const updated = [...previous, pointFromSnapshot(next)];
            return updated.length > HISTORY_LIMIT ? updated.slice(updated.length - HISTORY_LIMIT) : updated;
          });
        } catch {
          // ignore malformed frame
        }
      };
      socket.onclose = () => {
        setLive(false);
        if (!closed) retry = window.setTimeout(connect, 1500);
      };
      socket.onerror = () => { /* onclose retries */ };
    };
    connect();
    const poll = window.setInterval(() => { void refreshTerminals(); }, 1500);
    return () => {
      closed = true;
      window.clearTimeout(retry);
      window.clearInterval(poll);
      socket?.close();
    };
  }, [info, refreshTerminals]);

  useAlertEngine(snapshot, rules, setAlertEvents, useCallback((message: string) => pushToast(message, 'warning'), [pushToast]));

  const updateRules = useCallback((next: AlertRule[]) => {
    setRules(next);
    saveAlertRules(next);
  }, []);

  const clearEvents = useCallback(() => {
    setAlertEvents([]);
    saveAlertEvents([]);
  }, []);

  const openProcess = useCallback((filter: string) => {
    setProcessJump({ filter, nonce: Date.now() });
    navigate('processes');
  }, [navigate]);

  const launchWorkspace = useCallback(async (profile: WorkspaceProfile): Promise<WorkspaceLaunchResponse> => {
    try {
      const result = await apiLaunchWorkspace(profile.id);
      await refreshTerminals();
      return result;
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), 'error');
      throw err;
    }
  }, [pushToast, refreshTerminals]);

  const quickNewTerminal = useCallback(async (shell = 'powershell.exe') => {
    try {
      const created = await apiCreateTerminal({ shell, headless: false, cols: 120, rows: 32, title: shell.startsWith('cmd') ? '指令台 · CMD' : '指令台 · PowerShell' });
      setFreshIds((prev) => ({ ...prev, [created.id]: true }));
      setActiveTerminalId(created.id);
      setRequestedSession({ ids: [created.id], nonce: Date.now() });
      await refreshTerminals();
      navigate('terminals');
      pushToast(`已创建会话「${created.title}」`, 'success');
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), 'error');
    }
  }, [navigate, pushToast, refreshTerminals]);

  const launchWorkspaceAndOpen = useCallback(async (profile: WorkspaceProfile): Promise<WorkspaceLaunchResponse> => {
    const result = await launchWorkspace(profile);
    if (result.created.length > 0) {
      setRequestedSession({ ids: result.created.map((session) => session.id), nonce: Date.now() });
      setActiveTerminalId(result.created[0].id);
      navigate('terminals');
    }
    return result;
  }, [launchWorkspace, navigate]);

  const runningTerminals = useMemo(() => terminals.filter((terminal) => terminal.status === 'running').length, [terminals]);
  const toggleTheme = useCallback(() => setTheme((t) => t === 'ember' ? 'paper' : 'ember'), []);

  if (bootError) {
    return <div className="boot-screen"><div className="boot-card error"><h2>无法连接到 TermScope 后端</h2><p className="mono">{bootError}</p><p>请确认桌面后端（本地 API）已启动；浏览器开发模式下需设置有效的访问令牌。</p><button className="btn primary" onClick={() => window.location.reload()}>重试</button></div></div>;
  }
  if (!info) {
    return <div className="boot-screen"><div className="boot-card"><div className="spinner" /><h2>正在点亮暖铜驾驶舱…</h2><p className="muted">初始化本地遥测流与多终端控制面</p></div></div>;
  }

  return (
    <div className="app-shell">
      <Sidebar view={view} onNavigate={navigate} info={info} live={live} terminalCount={runningTerminals} alertCount={alertEvents.length} />
      <main className="main-area">
        <div className="top-utility-bar">
          <div className="top-breadcrumb"><span className="mono muted">TERMSCOPE</span><span className="muted">/</span><strong>{VIEW_TITLES[view]}</strong></div>
          <div className="top-actions">
            <button className="command-trigger" onClick={() => setPaletteOpen(true)}><IconCommand size={14} /><span>全局指令台</span><kbd>Ctrl K</kbd></button>
            <button className="btn xs ghost top-icon-btn" onClick={toggleTheme} title="切换暖铜深色 / 暖纸浅色主题"><IconSun size={14} />{theme === 'ember' ? '暖纸' : '暖铜'}</button>
            <button className="btn xs primary" onClick={() => void quickNewTerminal()}><IconPlus size={13} />快速会话</button>
            <button className="btn xs ghost hide-narrow" onClick={() => void openNewWindow()}>多开窗口</button>
          </div>
        </div>
        {view === 'overview' && (
          <Overview snapshot={snapshot} history={history} terminals={terminals} live={live} alertCount={alertEvents.length} onOpenProcesses={(filter) => openProcess(filter ?? '')} onOpenTerminals={() => navigate('terminals')} onOpenInsights={() => navigate('insights')} onLaunchFirstWorkspace={() => { if (workspaces[0]) void launchWorkspaceAndOpen(workspaces[0]).catch(() => {}); }} />
        )}
        {view === 'insights' && <Insights snapshot={snapshot} history={history} rules={rules} onRulesChange={updateRules} events={alertEvents} onClearEvents={clearEvents} pushToast={pushToast} />}
        {view === 'processes' && <Processes snapshot={snapshot} jump={processJump} pushToast={pushToast} confirm={setConfirm} />}
        {view === 'terminals' && (
          <Terminals info={info} terminals={terminals} external={externalTerminals} activeId={activeTerminalId} setActiveId={setActiveTerminalId} freshIds={freshIds} refreshTerminals={refreshTerminals} pushToast={pushToast} confirm={setConfirm} onCreated={(id) => { setFreshIds((prev) => ({ ...prev, [id]: true })); setActiveTerminalId(id); }} updateTerminal={updateTerminal} workspaces={workspaces} refreshWorkspaces={refreshWorkspaces} onLaunchWorkspace={launchWorkspaceAndOpen} requestedSession={requestedSession} />
        )}
        {view === 'settings' && <Settings info={info} setInfo={setInfo} pushToast={pushToast} theme={theme} onThemeChange={setTheme} />}
      </main>
      <CommandPalette open={paletteOpen} onClose={() => setPaletteOpen(false)} onNavigate={navigate} onNewTerminal={(shell) => void quickNewTerminal(shell)} onLaunchWorkspace={launchWorkspaceAndOpen} workspaces={workspaces} snapshot={snapshot} onOpenProcess={openProcess} theme={theme} onToggleTheme={toggleTheme} />
      <ConfirmDialog request={confirm} onClose={() => setConfirm(null)} />
      <Toasts items={toasts} />
    </div>
  );
}
