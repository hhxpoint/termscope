import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { apiGetHistory, apiGetSnapshot, apiListTerminals, initAppInfo, isTauri, wsSnapshot } from './api';
import type { AppInfo, HistorySample, Snapshot, TerminalInfo } from './types';
import { Sidebar } from './components/Sidebar';
import { ConfirmDialog, type ConfirmRequest } from './components/Modal';
import { Toasts, type ToastItem, type ToastKind } from './components/Toasts';
import { Overview } from './views/Overview';
import { Processes } from './views/Processes';
import { Terminals } from './views/Terminals';
import { Settings } from './views/Settings';

export type ViewKey = 'overview' | 'processes' | 'terminals' | 'settings';

const VIEW_KEYS: ViewKey[] = ['overview', 'processes', 'terminals', 'settings'];

function viewFromHash(): ViewKey {
  const hash = window.location.hash.replace(/^#\/?/, '');
  return (VIEW_KEYS as string[]).includes(hash) ? (hash as ViewKey) : 'overview';
}

export interface HistoryPoint {
  cpu: number;
  mem: number;
}

const HISTORY_LIMIT = 150;

function pointFromHistory(sample: HistorySample): HistoryPoint {
  return {
    cpu: sample.cpu_percent,
    mem: sample.mem_total_bytes > 0 ? (sample.mem_used_bytes / sample.mem_total_bytes) * 100 : 0,
  };
}

function pointFromSnapshot(snapshot: Snapshot): HistoryPoint {
  const { system } = snapshot;
  return {
    cpu: system.cpu_percent,
    mem: system.mem_total_bytes > 0 ? (system.mem_used_bytes / system.mem_total_bytes) * 100 : 0,
  };
}

export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [bootError, setBootError] = useState<string | null>(null);
  const [view, setView] = useState<ViewKey>(viewFromHash);
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [history, setHistory] = useState<HistoryPoint[]>([]);
  const [live, setLive] = useState(false);
  const [terminals, setTerminals] = useState<TerminalInfo[]>([]);
  const [activeTerminalId, setActiveTerminalId] = useState<string | null>(null);
  const [freshIds, setFreshIds] = useState<Record<string, true>>({});
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const [confirm, setConfirm] = useState<ConfirmRequest | null>(null);
  const [processJump, setProcessJump] = useState<{ filter: string; nonce: number } | null>(null);
  const toastSeq = useRef(0);

  const navigate = useCallback((next: ViewKey) => {
    setView(next);
    if (window.location.hash !== `#${next}`) {
      window.location.hash = next;
    }
  }, []);

  useEffect(() => {
    const onHashChange = () => setView(viewFromHash());
    window.addEventListener('hashchange', onHashChange);
    return () => window.removeEventListener('hashchange', onHashChange);
  }, []);

  const pushToast = useCallback((message: string, kind: ToastKind = 'info') => {
    toastSeq.current += 1;
    const id = toastSeq.current;
    setToasts((previous) => [...previous.slice(-3), { id, kind, message }]);
    window.setTimeout(() => {
      setToasts((previous) => previous.filter((item) => item.id !== id));
    }, 5000);
  }, []);

  const refreshTerminals = useCallback(async () => {
    try {
      const response = await apiListTerminals();
      setTerminals(response.terminals);
      setActiveTerminalId((current) => {
        if (current && response.terminals.some((terminal) => terminal.id === current)) return current;
        return response.terminals[0]?.id ?? null;
      });
    } catch {
      // transient API error; polling will retry
    }
  }, []);

  const updateTerminal = useCallback((updated: TerminalInfo) => {
    setTerminals((previous) => {
      if (!previous.some((terminal) => terminal.id === updated.id)) return previous;
      return previous.map((terminal) => (terminal.id === updated.id ? updated : terminal));
    });
  }, []);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const appInfo = await initAppInfo();
        if (cancelled) return;
        if (isTauri() && !appInfo.api_bound) {
          throw new Error(
            `本地 API 端口 ${appInfo.port} 未被 TermScope 占用（可能已被其他程序使用）。请释放该端口后重新启动。`,
          );
        }
        setInfo(appInfo);
        const [snap, hist, terms] = await Promise.all([
          apiGetSnapshot().catch(() => null),
          apiGetHistory().catch(() => [] as HistorySample[]),
          apiListTerminals()
            .then((response) => response.terminals)
            .catch(() => [] as TerminalInfo[]),
        ]);
        if (cancelled) return;
        if (snap) setSnapshot(snap);
        if (hist.length > 0) setHistory(hist.map(pointFromHistory).slice(-HISTORY_LIMIT));
        setTerminals(terms);
        setActiveTerminalId(terms[0]?.id ?? null);
      } catch (err) {
        if (!cancelled) setBootError(err instanceof Error ? err.message : String(err));
      }
    })();
    return () => {
      cancelled = true;
    };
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
      socket.onerror = () => {
        // onclose schedules the retry
      };
    };

    connect();
    const poll = window.setInterval(() => {
      void refreshTerminals();
    }, 3000);

    return () => {
      closed = true;
      window.clearTimeout(retry);
      window.clearInterval(poll);
      socket?.close();
    };
  }, [info, refreshTerminals]);

  const runningTerminals = useMemo(
    () => terminals.filter((terminal) => terminal.status === 'running').length,
    [terminals],
  );

  if (bootError) {
    return (
      <div className="boot-screen">
        <div className="boot-card error">
          <h2>无法连接到 TermScope 后端</h2>
          <p className="mono">{bootError}</p>
          <p>请确认桌面后端（本地 API）已启动；浏览器开发模式下需设置有效的访问令牌。</p>
          <button className="btn primary" onClick={() => window.location.reload()}>
            重试
          </button>
        </div>
      </div>
    );
  }

  if (!info) {
    return (
      <div className="boot-screen">
        <div className="boot-card">
          <div className="spinner" />
          <h2>正在启动 TermScope…</h2>
        </div>
      </div>
    );
  }

  return (
    <div className="app-shell">
      <Sidebar
        view={view}
        onNavigate={navigate}
        info={info}
        live={live}
        terminalCount={runningTerminals}
      />
      <main className="main-area">
        {view === 'overview' && (
          <Overview
            snapshot={snapshot}
            history={history}
            terminals={terminals}
            live={live}
            onOpenProcesses={(filter) => {
              setProcessJump({ filter: filter ?? '', nonce: Date.now() });
              navigate('processes');
            }}
            onOpenTerminals={() => navigate('terminals')}
          />
        )}
        {view === 'processes' && (
          <Processes snapshot={snapshot} jump={processJump} pushToast={pushToast} confirm={setConfirm} />
        )}
        {view === 'terminals' && (
          <Terminals
            info={info}
            terminals={terminals}
            activeId={activeTerminalId}
            setActiveId={setActiveTerminalId}
            freshIds={freshIds}
            refreshTerminals={refreshTerminals}
            pushToast={pushToast}
            confirm={setConfirm}
            onCreated={(id) => {
              setFreshIds((previous) => ({ ...previous, [id]: true }));
              setActiveTerminalId(id);
            }}
            updateTerminal={updateTerminal}
          />
        )}
        {view === 'settings' && <Settings info={info} setInfo={setInfo} pushToast={pushToast} />}
      </main>
      <ConfirmDialog request={confirm} onClose={() => setConfirm(null)} />
      <Toasts items={toasts} />
    </div>
  );
}
