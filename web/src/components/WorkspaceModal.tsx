import { useEffect, useState } from 'react';
import { apiCreateWorkspace, apiDeleteWorkspace, apiUpdateWorkspace } from '../api';
import type { WorkspaceInput, WorkspaceProfile, WorkspaceSessionSpec } from '../types';
import type { ToastKind } from './Toasts';
import { IconClose, IconPlus } from './Icons';

interface Props {
  open: boolean;
  onClose: () => void;
  workspaces: WorkspaceProfile[];
  onRefresh: () => Promise<void>;
  onLaunch: (profile: WorkspaceProfile) => Promise<unknown>;
  pushToast: (message: string, kind?: ToastKind) => void;
}

const emptySession = (): WorkspaceSessionSpec => ({
  shell: 'powershell.exe',
  title: '',
  cwd: '',
  command: '',
});

function toInput(profile: WorkspaceProfile): WorkspaceInput {
  return { name: profile.name, description: profile.description, color: profile.color, sessions: profile.sessions };
}

export function WorkspaceModal({ open, onClose, workspaces, onRefresh, onLaunch, pushToast }: Props) {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [draft, setDraft] = useState<WorkspaceInput>({ name: '', description: '', color: '#f29f58', sessions: [emptySession()] });
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => { if (event.key === 'Escape' && !busy) onClose(); };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, busy, onClose]);

  useEffect(() => {
    if (!open) return;
    if (selectedId) {
      const found = workspaces.find((w) => w.id === selectedId);
      if (found) {
        setDraft(toInput(found));
        return;
      }
    }
    if (workspaces[0]) {
      setSelectedId(workspaces[0].id);
      setDraft(toInput(workspaces[0]));
    }
    // Only re-sync from external store when opened or after a refresh; choose() sets drafts directly.
  }, [open, workspaces]);

  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  if (!open) return null;

  const choose = (profile: WorkspaceProfile) => {
    setSelectedId(profile.id);
    setDraft(toInput(profile));
  };

  const createNew = () => {
    setSelectedId(null);
    setDraft({ name: '我的协同工作区', description: '', color: '#f29f58', sessions: [emptySession(), { ...emptySession(), shell: 'cmd.exe' }] });
  };

  const updateSession = (index: number, patch: Partial<WorkspaceSessionSpec>) => {
    setDraft((prev) => ({ ...prev, sessions: prev.sessions.map((s, i) => (i === index ? { ...s, ...patch } : s)) }));
  };

  const save = async () => {
    setBusy(true);
    try {
      const payload: WorkspaceInput = {
        ...draft,
        sessions: draft.sessions.map((s) => ({
          ...s,
          title: s.title?.trim() || null,
          cwd: s.cwd?.trim() || null,
          command: s.command?.trim() || null,
          shell: s.shell?.trim() || null,
        })),
      };
      if (selectedId) await apiUpdateWorkspace(selectedId, payload);
      else {
        const created = await apiCreateWorkspace(payload);
        setSelectedId(created.id);
      }
      await onRefresh();
      pushToast('工作区配置已保存并跨窗口共享', 'success');
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), 'error');
    } finally {
      setBusy(false);
    }
  };

  const remove = async () => {
    if (!selectedId) {
      createNew();
      return;
    }
    setBusy(true);
    try {
      await apiDeleteWorkspace(selectedId);
      setSelectedId(null);
      await onRefresh();
      pushToast('工作区已删除（不影响已创建的终端）', 'success');
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), 'error');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="modal-overlay" onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div className="modal-card workspace-modal" role="dialog" aria-modal="true" aria-label="协同工作区编排">
        <div className="modal-title-row">
          <div><span className="eyebrow">WORKSPACE ORCHESTRATION</span><h3>多终端协同工作区</h3></div>
          <button className="icon-btn" onClick={onClose}><IconClose size={18} /></button>
        </div>
        <p className="muted workspace-intro">一次批量创建一组 ConPTY 会话，并在提示符就绪后投递各自的启动命令。配置持久化在本地后端，所有窗口共享。</p>
        <div className="workspace-modal-grid">
          <aside className="workspace-preset-list">
            <button className="btn primary block" onClick={createNew}><IconPlus size={14} />新建工作区</button>
            {workspaces.map((profile) => (
              <div key={profile.id} className={`workspace-preset ${selectedId === profile.id ? 'active' : ''}`} onClick={() => choose(profile)} role="button" tabIndex={0} onKeyDown={(e) => { if (e.key === 'Enter') choose(profile); }}>
                <div className="preset-card-head"><span className="preset-swatch" style={{ background: profile.color }} /><strong>{profile.name}</strong><span className="mono muted">{profile.sessions.length}</span></div>
                <p>{profile.description || '自定义协同会话组'}</p>
                <button className="btn xs ghost" disabled={busy} onClick={(e) => { e.stopPropagation(); void onLaunch(profile).then(onClose); }}>立即启动</button>
              </div>
            ))}
          </aside>
          <div className="workspace-editor">
            <div className="workspace-fields-row">
              <input className="input" value={draft.name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} placeholder="工作区名称" maxLength={40} />
              <label className="color-field" title="主题标记色"><input type="color" value={draft.color} onChange={(e) => setDraft({ ...draft, color: e.target.value })} /></label>
            </div>
            <input className="input" value={draft.description} onChange={(e) => setDraft({ ...draft, description: e.target.value })} placeholder="用途说明（可选）" maxLength={160} />
            <div className="session-spec-head"><span>会话编排（1–8 个）</span><button className="btn xs ghost" disabled={draft.sessions.length >= 8} onClick={() => setDraft({ ...draft, sessions: [...draft.sessions, emptySession()] })}><IconPlus size={12} />加一路会话</button></div>
            <div className="session-spec-list">
              {draft.sessions.map((spec, index) => (
                <div className="session-spec-row" key={index}>
                  <div className="session-spec-top">
                    <input className="input" value={spec.title ?? ''} onChange={(e) => updateSession(index, { title: e.target.value })} placeholder={`会话 ${index + 1} 标题`} />
                    <select className="input" value={spec.shell ?? 'powershell.exe'} onChange={(e) => updateSession(index, { shell: e.target.value })}>
                      <option value="powershell.exe">PowerShell</option>
                      <option value="cmd.exe">CMD</option>
                      <option value="pwsh.exe">PowerShell 7</option>
                    </select>
                    <button className="icon-btn" title="移除此会话" disabled={draft.sessions.length <= 1} onClick={() => setDraft({ ...draft, sessions: draft.sessions.filter((_, i) => i !== index) })}><IconClose size={14} /></button>
                  </div>
                  <input className="input mono" value={spec.cwd ?? ''} onChange={(e) => updateSession(index, { cwd: e.target.value })} placeholder="工作目录（留空继承）" spellCheck={false} />
                  <input className="input mono" value={spec.command ?? ''} onChange={(e) => updateSession(index, { command: e.target.value })} placeholder="启动后自动执行的单行命令（可选）" spellCheck={false} />
                </div>
              ))}
            </div>
            <div className="modal-actions workspace-actions">
              <button className="btn danger-ghost" disabled={busy} onClick={() => void remove()}>删除</button>
              <div className="flex-spacer" />
              <button className="btn ghost" onClick={onClose}>关闭</button>
              <button className="btn primary" disabled={busy} onClick={() => void save()}>{busy ? '处理中…' : '保存工作区'}</button>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
