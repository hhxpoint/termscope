import { useEffect, useMemo, useState } from 'react';
import type { AppInfo, ExternalTerminal, TerminalInfo, WorkspaceLaunchResponse, WorkspaceProfile } from '../types';
import type { ConfirmRequest } from '../components/Modal';
import type { ToastKind } from '../components/Toasts';
import { apiAttachExternal, apiBroadcastInput, apiCloseTerminal, apiCreateTerminal, apiTerminalInput } from '../api';
import { TerminalPane } from '../components/TerminalPane';
import { WorkspaceModal } from '../components/WorkspaceModal';
import { IconClose, IconPlus, IconTerminal } from '../components/Icons';

interface TerminalsProps {
  info: AppInfo;
  terminals: TerminalInfo[];
  external: ExternalTerminal[];
  activeId: string | null;
  setActiveId: (id: string | null) => void;
  freshIds: Record<string, true>;
  refreshTerminals: () => Promise<void>;
  pushToast: (message: string, kind?: ToastKind) => void;
  confirm: (request: ConfirmRequest) => void;
  onCreated: (id: string) => void;
  updateTerminal: (info: TerminalInfo) => void;
  workspaces: WorkspaceProfile[];
  refreshWorkspaces: () => Promise<void>;
  onLaunchWorkspace: (profile: WorkspaceProfile) => Promise<WorkspaceLaunchResponse>;
  requestedSession: { ids: string[]; nonce: number } | null;
}

interface Snippet {
  id: string;
  label: string;
  command: string;
}

const DEFAULT_SNIPPETS: Snippet[] = [
  { id: 'git-status', label: 'Git 工作区状态', command: 'git status --short --branch' },
  { id: 'dir', label: '列出当前目录', command: 'dir' },
  { id: 'cargo-check', label: 'Rust 快速检查', command: 'cargo check' },
  { id: 'top-proc', label: 'Top 15 CPU 进程', command: 'Get-Process | Sort-Object CPU -Descending | Select-Object -First 15 Name,CPU,WorkingSet' },
  { id: 'netstat', label: '监听端口检查', command: 'netstat -ano | findstr LISTENING' },
  { id: 'cls', label: '清屏', command: 'cls' },
];

const SHELLS = [
  { value: 'cmd.exe', label: '命令提示符 (cmd.exe)' },
  { value: 'powershell.exe', label: 'Windows PowerShell' },
  { value: 'pwsh.exe', label: 'PowerShell 7 (pwsh)' },
];

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

function loadSnippets(): Snippet[] {
  try {
    const parsed = JSON.parse(localStorage.getItem('termscope_snippets_v1') ?? 'null') as Snippet[] | null;
    return Array.isArray(parsed) && parsed.length > 0 ? parsed : DEFAULT_SNIPPETS;
  } catch {
    return DEFAULT_SNIPPETS;
  }
}

export function Terminals({
  info,
  terminals,
  external,
  activeId,
  setActiveId,
  freshIds,
  refreshTerminals,
  pushToast,
  confirm,
  onCreated,
  updateTerminal,
  workspaces,
  refreshWorkspaces,
  onLaunchWorkspace,
  requestedSession,
}: TerminalsProps) {
  const [shell, setShell] = useState('cmd.exe');
  const [cwd, setCwd] = useState('');
  const [creating, setCreating] = useState(false);
  const [split, setSplit] = useState<1 | 2 | 4>(1);
  const [paneIds, setPaneIds] = useState<(string | null)[]>([activeId]);
  const [focusedPane, setFocusedPane] = useState(0);
  const [workspaceOpen, setWorkspaceOpen] = useState(false);
  const [snippetsOpen, setSnippetsOpen] = useState(false);
  const [snippets, setSnippets] = useState<Snippet[]>(loadSnippets);
  const [customSnippet, setCustomSnippet] = useState('');
  const [customLabel, setCustomLabel] = useState('');
  const [snippetScope, setSnippetScope] = useState<'active' | 'broadcast'>('active');
  const [broadcastOn, setBroadcastOn] = useState(false);
  const [broadcastTargets, setBroadcastTargets] = useState<string[]>([]);
  const [broadcastText, setBroadcastText] = useState('');
  const [sending, setSending] = useState(false);

  useEffect(() => {
    setPaneIds((prev) => {
      const next = Array<string | null>(split).fill(null);
      for (let i = 0; i < split; i++) {
        const candidate = prev[i];
        if (candidate && terminals.some((t) => t.id === candidate)) next[i] = candidate;
      }
      for (let i = 0; i < split; i++) {
        if (!next[i]) {
          const unused = terminals.find((t) => !next.includes(t.id));
          next[i] = unused?.id ?? null;
        }
      }
      if (next.length === prev.length && next.every((id, i) => id === prev[i])) return prev;
      return next;
    });
  }, [split, terminals]);

  useEffect(() => {
    if (!requestedSession || requestedSession.ids.length === 0) return;
    const count = requestedSession.ids.length >= 4 ? 4 : requestedSession.ids.length >= 2 ? 2 : 1;
    setSplit(count);
    setFocusedPane(0);
    setPaneIds(Array.from({ length: count }, (_, i) => requestedSession.ids[i] ?? null));
    setActiveId(requestedSession.ids[0]);
  }, [requestedSession, setActiveId]);

  const active = terminals.find((t) => t.id === (paneIds[focusedPane] ?? activeId)) ?? null;
  const running = useMemo(() => terminals.filter((t) => t.status === 'running'), [terminals]);
  const effectiveTargets = broadcastTargets.length > 0 ? broadcastTargets : running.map((t) => t.id);

  const assignPane = (index: number, id: string | null) => {
    setPaneIds((prev) => prev.map((value, i) => (i === index ? id : value)));
    if (id) setActiveId(id);
  };

  const create = async (targetShell = shell) => {
    if (creating) return;
    setCreating(true);
    try {
      const created = await apiCreateTerminal({
        shell: targetShell,
        cwd: cwd.trim() || undefined,
        headless: false,
        cols: 120,
        rows: 32,
      });
      await refreshTerminals();
      onCreated(created.id);
      assignPane(focusedPane, created.id);
      setCwd('');
      pushToast(`已创建终端「${created.title}」`, 'success');
    } catch (err) {
      pushToast(errorText(err), 'error');
    } finally {
      setCreating(false);
    }
  };

  const launchWorkspace = async (profile: WorkspaceProfile): Promise<WorkspaceLaunchResponse> => {
    const result = await onLaunchWorkspace(profile);
    await refreshTerminals();
    if (result.created.length > 0) {
      const nextCount: 1 | 2 | 4 = result.created.length >= 3 ? 4 : result.created.length === 2 ? 2 : 1;
      setSplit(nextCount);
      setPaneIds(Array<string | null>(nextCount).fill(null).map((_, i) => result.created[i]?.id ?? null));
      setFocusedPane(0);
    }
    if (result.failed.length > 0) {
      pushToast(`工作区已创建 ${result.created.length} 路，失败 ${result.failed.length} 路：${result.failed[0].error}`, 'warning');
    } else {
      pushToast(`工作区「${profile.name}」已启动 ${result.created.length} 路协同会话`, 'success');
    }
    return result;
  };

  const attachExternal = async (candidate: ExternalTerminal) => {
    try {
      const attached = await apiAttachExternal(candidate.pid);
      await refreshTerminals();
      assignPane(focusedPane, attached.id);
      pushToast(`已接入外部终端 ${candidate.name}（PID ${candidate.pid}），双向同步已开启`, 'success');
    } catch (err) {
      pushToast(errorText(err), 'error');
    }
  };

  const requestClose = (session: TerminalInfo) => {
    const isExternal = session.kind === 'external';
    confirm({
      title: isExternal ? `断开外部终端「${session.title}」？` : `关闭终端「${session.title}」？`,
      message: isExternal
        ? '只断开 TermScope 的镜像接入，不会结束外部终端或其中的任何进程，外部窗口仍可继续使用。'
        : session.status === 'running'
          ? '该终端仍在运行，关闭会结束其中的 shell 及其所有子进程。'
          : '该会话已结束，关闭后其输出缓冲将被清除。',
      detail: `${session.shell}${session.pid ? ` · PID ${session.pid}` : ''}`,
      confirmLabel: isExternal ? '断开接入' : '关闭会话',
      danger: !isExternal && session.status === 'running',
      onConfirm: async () => {
        try {
          const outcome = await apiCloseTerminal(session.id);
          await refreshTerminals();
          pushToast(
            isExternal
              ? '已断开外部终端镜像，原终端不受影响'
              : outcome.killed.length > 0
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

  const sendCommand = async (command: string, scope: 'active' | 'broadcast' = 'broadcast') => {
    const trimmed = command.trim();
    if (!trimmed || sending) return;
    setSending(true);
    try {
      if (scope === 'active') {
        if (!active || active.status !== 'running') {
          pushToast('当前窗格没有可写的运行中会话', 'warning');
          return;
        }
        await apiTerminalInput(active.id, `${trimmed}\r`);
        pushToast(`已向「${active.title}」发送命令`, 'success');
      } else {
        if (effectiveTargets.length === 0) {
          pushToast('没有运行中的目标会话', 'warning');
          return;
        }
        const response = await apiBroadcastInput(effectiveTargets, `${trimmed}\r`);
        pushToast(`广播已投递 ${response.delivered.length} 路会话${response.failed.length ? `，${response.failed.length} 路失败` : ''}`, response.failed.length ? 'warning' : 'success');
      }
      setBroadcastText('');
    } catch (err) {
      pushToast(errorText(err), 'error');
    } finally {
      setSending(false);
    }
  };

  const addCustomSnippet = () => {
    const command = customSnippet.trim();
    if (!command) return;
    const next = [...snippets, { id: `s-${Date.now()}`, label: customLabel.trim() || command.slice(0, 24), command }];
    setSnippets(next);
    localStorage.setItem('termscope_snippets_v1', JSON.stringify(next));
    setCustomSnippet('');
    setCustomLabel('');
    pushToast('命令片段已保存', 'success');
  };

  return (
    <div className="view terminals-view">
      <header className="view-header terminals-header">
        <div>
          <span className="eyebrow">CONPTY · MULTI-SESSION ORCHESTRATION</span>
          <h1>多终端协同</h1>
          <p>托管会话、外部镜像与自动化工作区共享同一后端；支持 1/2/4 分屏对照与显式多会话广播。</p>
        </div>
        <div className="term-header-actions">
          <div className="segmented" aria-label="终端分屏布局">
            {([1, 2, 4] as const).map((count) => (
              <button key={count} className={split === count ? 'active' : ''} onClick={() => { setSplit(count); setFocusedPane(0); }}>{count === 1 ? '单屏' : count === 2 ? '双屏' : '四宫格'}</button>
            ))}
          </div>
          <button className="btn ghost" onClick={() => setWorkspaceOpen(true)}>协同工作区 <span className="mono muted">{workspaces.length}</span></button>
          <button className="btn ghost" onClick={() => setSnippetsOpen(true)}>命令片段</button>
          <button className={`btn ${broadcastOn ? 'primary' : 'ghost'}`} onClick={() => setBroadcastOn((v) => !v)}>{broadcastOn ? '退出广播' : '广播模式'}</button>
        </div>
      </header>

      {workspaces.length > 0 && (
        <div className="workspace-quick-strip">
          <span className="mono muted">一键编排</span>
          {workspaces.slice(0, 4).map((profile) => (
            <button key={profile.id} className="workspace-chip" onClick={() => void launchWorkspace(profile)}>
              <span className="preset-swatch" style={{ background: profile.color }} />
              {profile.name}<span className="mono muted">×{profile.sessions.length}</span>
            </button>
          ))}
          <button className="link-btn" onClick={() => setWorkspaceOpen(true)}>编排管理 →</button>
        </div>
      )}

      {broadcastOn && (
        <div className="broadcast-bar">
          <div className="broadcast-head"><span className="status-pill warn">广播开启</span><strong>输入将同时投递到 {effectiveTargets.length} 个目标会话</strong><span className="muted">仅对勾选目标生效；默认全部运行中会话</span></div>
          <div className="broadcast-targets">
            {running.map((session) => {
              const checked = broadcastTargets.length === 0 || broadcastTargets.includes(session.id);
              return <label key={session.id} className={`target-chip ${checked ? 'checked' : ''}`}><input type="checkbox" checked={checked} onChange={() => {
                setBroadcastTargets((prev) => {
                  const current = prev.length === 0 ? running.map((r) => r.id) : prev;
                  return current.includes(session.id) ? current.filter((id) => id !== session.id) : [...current, session.id];
                });
              }} />{session.title}</label>;
            })}
          </div>
          <form className="broadcast-compose" onSubmit={(e) => { e.preventDefault(); void sendCommand(broadcastText, 'broadcast'); }}>
            <input className="input mono" value={broadcastText} onChange={(e) => setBroadcastText(e.target.value)} placeholder="例如：echo $env:COMPUTERNAME （按 Enter 广播执行）" spellCheck={false} />
            <button className="btn primary" type="submit" disabled={sending || !broadcastText.trim()}>广播执行</button>
          </form>
        </div>
      )}

      <div className="terminals-layout enhanced">
        <aside className="term-sidebar panel">
          <div className="term-create">
            <div className="section-mini-title"><span>托管会话</span><span className="mono muted">{running.length} 运行中</span></div>
            <select className="input" value={shell} onChange={(event) => setShell(event.target.value)}>
              {SHELLS.map((item) => <option key={item.value} value={item.value}>{item.label}</option>)}
            </select>
            <input className="input" value={cwd} onChange={(event) => setCwd(event.target.value)} placeholder="工作目录（可选，留空继承）" spellCheck={false} />
            <button className="btn primary block" onClick={() => void create()} disabled={creating}><IconPlus size={15} />{creating ? '创建中…' : '新建独立终端'}</button>
          </div>
          <div className="term-list">
            {terminals.length === 0 && <div className="term-list-empty">暂无会话，可点击上方新建或启动工作区</div>}
            {terminals.map((session) => (
              <div key={session.id} className={`term-item ${paneIds[focusedPane] === session.id ? 'active' : ''}`} onClick={() => assignPane(focusedPane, session.id)} role="button" tabIndex={0} onKeyDown={(event) => { if (event.key === 'Enter') assignPane(focusedPane, session.id); }}>
                <span className={`term-dot ${session.kind === 'external' ? 'external' : session.status}`} />
                <div className="term-item-body">
                  <div className="term-item-title ellipsis">{session.kind === 'external' && <span className="kind-badge">外部</span>}{session.title}</div>
                  <div className="term-item-sub ellipsis">{session.status === 'running' ? `PID ${session.pid ?? '—'} · ${session.cols}×${session.rows}` : `${session.kind === 'external' ? '已断开' : '已退出'}${session.exit_code !== null ? ` · 码 ${session.exit_code}` : ''}`}</div>
                </div>
                <button className="icon-btn" title="关闭会话" onClick={(event) => { event.stopPropagation(); requestClose(session); }}><IconClose size={14} /></button>
              </div>
            ))}
            <div className="ext-section">
              <div className="ext-head"><span>外部终端发现</span><span className="mono">{external.length}</span></div>
              {external.length === 0 && <div className="term-list-empty compact">暂无可接入的外部交互 Shell</div>}
              {external.map((candidate) => (
                <div className="ext-item" key={candidate.pid}>
                  <span className="term-dot external" />
                  <div className="term-item-body"><div className="term-item-title ellipsis">{candidate.name} <span className="mono muted">#{candidate.pid}</span></div><div className="term-item-sub ellipsis" title={candidate.cmd ?? ''}>{candidate.parent_name ? `来自 ${candidate.parent_name}` : '外部进程'} · 双向镜像</div></div>
                  <button className="btn xs primary" onClick={() => void attachExternal(candidate)}>接入</button>
                </div>
              ))}
            </div>
          </div>
        </aside>

        <section className={`terminal-grid split-${split}`}>
          {Array.from({ length: split }, (_, index) => {
            const session = terminals.find((t) => t.id === paneIds[index]) ?? null;
            const usedElsewhere = (id: string) => paneIds.some((value, i) => i !== index && value === id);
            return (
              <div key={index} className={`term-pane-card panel ${focusedPane === index ? 'focused' : ''}`} onMouseDown={() => setFocusedPane(index)}>
                {session ? (
                  <>
                    <div className="terminal-bar pane-bar">
                      <div className="pane-select-wrap">
                        <span className={`term-dot ${session.kind === 'external' ? 'external' : session.status}`} />
                        <select className="pane-session-select" value={session.id} onChange={(e) => assignPane(index, e.target.value)} aria-label={`窗格 ${index + 1} 会话选择`}>
                          {terminals.map((option) => <option key={option.id} value={option.id} disabled={usedElsewhere(option.id)}>{option.title} #{option.pid ?? option.id.slice(0, 6)}</option>)}
                        </select>
                        {session.kind === 'external' && <span className="kind-badge">外部镜像</span>}
                      </div>
                      <div className="terminal-bar-meta">
                        <span className="mono muted pane-dim">{session.cols}×{session.rows}</span>
                        <span className={`status-pill ${session.status === 'running' ? 'ok' : 'muted'}`}>{session.status === 'running' ? (session.kind === 'external' ? '双向同步' : '运行中') : `退出 ${session.exit_code ?? ''}`}</span>
                        <button className="icon-btn" title={session.kind === 'external' ? '断开镜像' : '关闭会话'} onClick={() => requestClose(session)}><IconClose size={14} /></button>
                      </div>
                    </div>
                    <div className="terminal-body">
                      <TerminalPane
                        key={session.id}
                        session={session}
                        active={focusedPane === index}
                        fresh={Boolean(freshIds[session.id])}
                        onInfo={updateTerminal}
                        onExit={() => { updateTerminal({ ...session, status: 'exited' }); void refreshTerminals(); }}
                      />
                    </div>
                  </>
                ) : (
                  <div className="terminal-empty compact-empty">
                    <span className="terminal-empty-icon"><IconTerminal size={24} /></span>
                    <h3>窗格 {index + 1} 空闲</h3>
                    <p>在左侧点击已有会话，或新建一路独立终端填入此窗格。</p>
                    <button className="btn primary xs" disabled={creating} onClick={() => void create()}>在此新建会话</button>
                  </div>
                )}
              </div>
            );
          })}
          {split === 1 && !active && terminals.length > 0 && (
            <div className="empty-row">在左侧选择会话以载入窗格</div>
          )}
        </section>
      </div>
      <div className="term-foot-meta muted">本地 API：<span className="mono">{info.api_base || `http://127.0.0.1:${info.port}`}</span> · 会话由后端托管，关闭任一窗口不会中断其他窗口正在查看的终端</div>

      <WorkspaceModal open={workspaceOpen} onClose={() => setWorkspaceOpen(false)} workspaces={workspaces} onRefresh={refreshWorkspaces} onLaunch={launchWorkspace} pushToast={pushToast} />

      {snippetsOpen && (
        <div className="modal-overlay" onMouseDown={(e) => { if (e.target === e.currentTarget) setSnippetsOpen(false); }}>
          <div className="modal-card snippet-modal" role="dialog" aria-modal="true" aria-label="命令片段库">
            <div className="modal-title-row"><div><span className="eyebrow">COMMAND LIBRARY</span><h3>命令片段与定向发送</h3></div><button className="icon-btn" onClick={() => setSnippetsOpen(false)}><IconClose size={18} /></button></div>
            <div className="snippet-scope-row"><span>发送目标</span><div className="segmented"><button className={snippetScope === 'active' ? 'active' : ''} onClick={() => setSnippetScope('active')}>当前会话：{active?.title ?? '无'}</button><button className={snippetScope === 'broadcast' ? 'active' : ''} onClick={() => setSnippetScope('broadcast')}>广播目标（{effectiveTargets.length}）</button></div></div>
            <div className="snippet-list">
              {snippets.map((snippet) => (
                <div className="snippet-item" key={snippet.id}>
                  <div className="snippet-text"><strong>{snippet.label}</strong><code className="mono">{snippet.command}</code></div>
                  <button className="btn xs primary" disabled={sending} onClick={() => void sendCommand(snippet.command, snippetScope)}>发送</button>
                  <button className="icon-btn" title="删除片段" onClick={() => {
                    const next = snippets.filter((s) => s.id !== snippet.id);
                    setSnippets(next);
                    localStorage.setItem('termscope_snippets_v1', JSON.stringify(next));
                  }}><IconClose size={13} /></button>
                </div>
              ))}
            </div>
            <div className="snippet-add">
              <input className="input" value={customLabel} onChange={(e) => setCustomLabel(e.target.value)} placeholder="片段名称" />
              <input className="input mono" value={customSnippet} onChange={(e) => setCustomSnippet(e.target.value)} placeholder="单行命令内容" spellCheck={false} />
              <button className="btn primary" onClick={addCustomSnippet}>保存片段</button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
