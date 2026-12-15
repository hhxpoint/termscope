import { useState } from 'react';
import type { AppInfo, TerminalInfo } from '../types';
import type { ConfirmRequest } from '../components/Modal';
import type { ToastKind } from '../components/Toasts';
import { apiCloseTerminal, apiCreateTerminal } from '../api';
import { TerminalPane } from '../components/TerminalPane';
import { IconClose, IconPlus, IconTerminal } from '../components/Icons';

interface TerminalsProps {
  info: AppInfo;
  terminals: TerminalInfo[];
  activeId: string | null;
  setActiveId: (id: string | null) => void;
  freshIds: Record<string, true>;
  refreshTerminals: () => Promise<void>;
  pushToast: (message: string, kind?: ToastKind) => void;
  confirm: (request: ConfirmRequest) => void;
  onCreated: (id: string) => void;
  updateTerminal: (info: TerminalInfo) => void;
}

const SHELLS = [
  { value: 'cmd.exe', label: '命令提示符 (cmd.exe)' },
  { value: 'powershell.exe', label: 'Windows PowerShell' },
  { value: 'pwsh.exe', label: 'PowerShell 7 (pwsh)' },
];

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export function Terminals({
  info,
  terminals,
  activeId,
  setActiveId,
  freshIds,
  refreshTerminals,
  pushToast,
  confirm,
  onCreated,
  updateTerminal,
}: TerminalsProps) {
  const [shell, setShell] = useState('cmd.exe');
  const [cwd, setCwd] = useState('');
  const [creating, setCreating] = useState(false);

  const active = terminals.find((terminal) => terminal.id === activeId) ?? null;

  const create = async () => {
    if (creating) return;
    setCreating(true);
    try {
      const created = await apiCreateTerminal({
        shell,
        cwd: cwd.trim() || undefined,
        headless: false,
        cols: 120,
        rows: 32,
      });
      await refreshTerminals();
      onCreated(created.id);
      setCwd('');
      pushToast(`已创建终端「${created.title}」`, 'success');
    } catch (err) {
      pushToast(errorText(err), 'error');
    } finally {
      setCreating(false);
    }
  };

  const requestClose = (session: TerminalInfo) => {
    confirm({
      title: `关闭终端「${session.title}」？`,
      message:
        session.status === 'running'
          ? '该终端仍在运行，关闭会结束其中的 shell 及其所有子进程。'
          : '该会话已结束，关闭后其输出缓冲将被清除。',
      detail: `${session.shell}${session.pid ? ` · PID ${session.pid}` : ''}`,
      confirmLabel: '关闭会话',
      danger: session.status === 'running',
      onConfirm: async () => {
        try {
          const outcome = await apiCloseTerminal(session.id);
          await refreshTerminals();
          pushToast(
            outcome.killed.length > 0
              ? `已关闭会话并结束 ${outcome.killed.length} 个进程`
              : '已关闭会话',
            'success',
          );
        } catch (err) {
          pushToast(errorText(err), 'error');
        }
      },
    });
  };

  return (
    <div className="view terminals-view">
      <header className="view-header">
        <div>
          <h1>终端</h1>
          <p>每个会话运行在独立的 ConPTY 中；切换视图或关闭窗口不会中断会话，Agent 可通过本地 API 读写同一批会话。</p>
        </div>
        <div className="header-meta">
          <span className="status-pill ok">{terminals.filter((terminal) => terminal.status === 'running').length} 运行中</span>
          <span className="mono muted">{terminals.length} 个会话</span>
        </div>
      </header>

      <div className="terminals-layout">
        <aside className="term-sidebar panel">
          <div className="term-create">
            <select className="input" value={shell} onChange={(event) => setShell(event.target.value)}>
              {SHELLS.map((item) => (
                <option key={item.value} value={item.value}>
                  {item.label}
                </option>
              ))}
            </select>
            <input
              className="input"
              value={cwd}
              onChange={(event) => setCwd(event.target.value)}
              placeholder="工作目录（可选，留空继承）"
              spellCheck={false}
            />
            <button className="btn primary block" onClick={create} disabled={creating}>
              <IconPlus size={15} />
              {creating ? '创建中…' : '新建终端'}
            </button>
          </div>
          <div className="term-list">
            {terminals.length === 0 && <div className="term-list-empty">暂无会话</div>}
            {terminals.map((session) => (
              <div
                key={session.id}
                className={`term-item ${session.id === activeId ? 'active' : ''}`}
                onClick={() => setActiveId(session.id)}
                role="button"
                tabIndex={0}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' || event.key === ' ') setActiveId(session.id);
                }}
              >
                <span className={`term-dot ${session.status}`} />
                <div className="term-item-body">
                  <div className="term-item-title ellipsis">{session.title}</div>
                  <div className="term-item-sub ellipsis">
                    {session.status === 'running'
                      ? `PID ${session.pid ?? '—'} · 运行中`
                      : `已退出${session.exit_code !== null ? ` · 退出码 ${session.exit_code}` : ''}`}
                  </div>
                </div>
                <button
                  className="icon-btn"
                  title="关闭会话"
                  onClick={(event) => {
                    event.stopPropagation();
                    requestClose(session);
                  }}
                >
                  <IconClose size={14} />
                </button>
              </div>
            ))}
          </div>
        </aside>

        <section className="terminal-stage panel">
          {active ? (
            <>
              <div className="terminal-bar">
                <div className="terminal-bar-title">
                  <span className={`term-dot ${active.status}`} />
                  <strong className="ellipsis">{active.title}</strong>
                  <span className="muted mono ellipsis">{active.shell}</span>
                </div>
                <div className="terminal-bar-meta">
                  {active.pid ? <span className="mono muted">PID {active.pid}</span> : null}
                  <span className="mono muted">
                    {active.cols}×{active.rows}
                  </span>
                  <span className={`status-pill ${active.status === 'running' ? 'ok' : 'muted'}`}>
                    {active.status === 'running'
                      ? '运行中'
                      : `已退出${active.exit_code !== null ? ` (${active.exit_code})` : ''}`}
                  </span>
                  <button className="btn xs ghost" onClick={() => requestClose(active)}>
                    <IconClose size={13} />
                    关闭
                  </button>
                </div>
              </div>
              <div className="terminal-body">
                <TerminalPane
                  key={active.id}
                  session={active}
                  active
                  fresh={Boolean(freshIds[active.id])}
                  onInfo={updateTerminal}
                  onExit={(code) => {
                    updateTerminal({ ...active, status: 'exited', exit_code: code });
                    void refreshTerminals();
                  }}
                />
              </div>
            </>
          ) : (
            <div className="terminal-empty">
              <span className="terminal-empty-icon">
                <IconTerminal size={30} />
              </span>
              <h3>还没有终端会话</h3>
              <p>在左侧选择 Shell 并点击「新建终端」。会话由后端持续托管，可随时切回查看完整输出。</p>
              <p className="muted">
                本地面向 Agent 的 API：{info.api_base || 'http://127.0.0.1:47921'}（支持创建会话、写入输入、轮询/流式读取输出）
              </p>
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
