import { useEffect, useMemo, useRef, useState } from 'react';
import type { ViewKey } from '../App';
import type { Snapshot, WorkspaceProfile } from '../types';
import { openNewWindow } from '../api';
import { IconClose } from './Icons';

interface CommandItem {
  id: string;
  group: string;
  title: string;
  hint: string;
  keywords: string;
  run: () => void | Promise<void>;
}

interface Props {
  open: boolean;
  onClose: () => void;
  onNavigate: (view: ViewKey) => void;
  onNewTerminal: (shell?: string) => void;
  onLaunchWorkspace: (profile: WorkspaceProfile) => Promise<unknown>;
  workspaces: WorkspaceProfile[];
  snapshot: Snapshot | null;
  onOpenProcess: (filter: string) => void;
  theme: 'ember' | 'paper';
  onToggleTheme: () => void;
}

export function CommandPalette({ open, onClose, onNavigate, onNewTerminal, onLaunchWorkspace, workspaces, snapshot, onOpenProcess, theme, onToggleTheme }: Props) {
  const [query, setQuery] = useState('');
  const [index, setIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (open) {
      setQuery('');
      setIndex(0);
      window.setTimeout(() => inputRef.current?.focus(), 30);
    }
  }, [open]);

  const items = useMemo<CommandItem[]>(() => {
    const base: CommandItem[] = [
      { id: 'v-overview', group: '导航', title: '前往总览', hint: '系统核心指标与双 GPU 态势', keywords: 'overview home 总览', run: () => onNavigate('overview') },
      { id: 'v-insights', group: '导航', title: '前往资源洞察与告警', hint: '时间序列、分位数、阈值规则与进程生灭', keywords: 'insights alert chart 洞察 告警', run: () => onNavigate('insights') },
      { id: 'v-processes', group: '导航', title: '前往进程治理', hint: '列表/进程树、排序筛选、安全结束与工作集裁剪', keywords: 'process 进程', run: () => onNavigate('processes') },
      { id: 'v-terminals', group: '导航', title: '前往多终端协同', hint: '分屏、工作区、外部终端镜像、命令片段与广播', keywords: 'terminal 终端 分屏', run: () => onNavigate('terminals') },
      { id: 'v-settings', group: '导航', title: '前往设置中心', hint: '主题、自启、API 令牌与安全护栏', keywords: 'settings 设置', run: () => onNavigate('settings') },
      { id: 'new-cmd', group: '会话', title: '新建 CMD 会话', hint: '由后端 ConPTY 托管并立即打开', keywords: 'cmd new terminal 新建 命令提示符', run: () => onNewTerminal('cmd.exe') },
      { id: 'new-ps', group: '会话', title: '新建 PowerShell 会话', hint: '立即创建并接入终端工作区', keywords: 'powershell new terminal 新建', run: () => onNewTerminal('powershell.exe') },
      { id: 'theme', group: '系统', title: theme === 'ember' ? '切换为暖纸浅色主题' : '切换为暖铜深色主题', hint: '跨窗口同步外观偏好', keywords: 'theme paper ember 主题 暖色 浅色', run: onToggleTheme },
      { id: 'window', group: '系统', title: '新建共享后端窗口', hint: '与当前窗口共享会话、端口和实时采样', keywords: 'window multi 多窗口', run: () => openNewWindow() },
    ];
    const ws = workspaces.map((profile) => ({
      id: `ws-${profile.id}`,
      group: '工作区',
      title: `启动工作区：${profile.name}`,
      hint: `${profile.sessions.length} 路会话 · ${profile.description || '一键编排'}`,
      keywords: `workspace 工作区 ${profile.name}`,
      run: async () => { await onLaunchWorkspace(profile); onNavigate('terminals'); },
    }));
    const procs = (snapshot?.processes ?? [])
      .filter((p) => !query.trim() || p.name.toLowerCase().includes(query.toLowerCase()) || String(p.pid) === query.trim())
      .sort((a, b) => b.cpu_percent - a.cpu_percent)
      .slice(0, query.trim() ? 10 : 5)
      .map((p) => ({
        id: `p-${p.pid}`,
        group: '进程定位',
        title: `${p.name}  ·  #${p.pid}`,
        hint: `CPU ${p.cpu_percent.toFixed(1)}% · 在进程页中查看并安全处置`,
        keywords: `${p.name} ${p.pid} process`,
        run: () => onOpenProcess(String(p.pid)),
      }));
    return [...base, ...ws, ...procs];
  }, [onLaunchWorkspace, onNavigate, onNewTerminal, onOpenProcess, onToggleTheme, query, snapshot, theme, workspaces]);

  const needle = query.trim().toLowerCase();
  const filtered = items.filter((item) => !needle || `${item.title} ${item.keywords}`.toLowerCase().includes(needle)).slice(0, 18);

  useEffect(() => { setIndex(0); }, [query]);
  useEffect(() => { if (index >= filtered.length) setIndex(0); }, [filtered.length, index]);

  if (!open) return null;

  const runItem = (item: CommandItem | undefined) => {
    if (!item) return;
    onClose();
    void item.run();
  };

  return (
    <div className="modal-overlay palette-overlay" onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div className="command-palette" role="dialog" aria-modal="true" aria-label="全局指令台">
        <div className="palette-input-row">
          <span className="mono palette-prompt">›_</span>
          <input ref={inputRef} value={query} onChange={(e) => setQuery(e.target.value)} placeholder="输入命令、页面、工作区、进程名或 PID…" onKeyDown={(e) => {
            if (e.key === 'Escape') onClose();
            else if (e.key === 'ArrowDown') { e.preventDefault(); setIndex((i) => Math.min(filtered.length - 1, i + 1)); }
            else if (e.key === 'ArrowUp') { e.preventDefault(); setIndex((i) => Math.max(0, i - 1)); }
            else if (e.key === 'Enter') { e.preventDefault(); runItem(filtered[index]); }
          }} />
          <kbd>ESC</kbd>
          <button className="icon-btn" onClick={onClose}><IconClose size={16} /></button>
        </div>
        <div className="palette-list">
          {filtered.length === 0 && <div className="palette-empty">没有匹配的指令或进程</div>}
          {filtered.map((item, i) => (
            <button key={item.id} className={`palette-item ${i === index ? 'active' : ''}`} onMouseEnter={() => setIndex(i)} onClick={() => runItem(item)}>
              <span className="palette-group">{item.group}</span>
              <span className="palette-body"><strong>{item.title}</strong><span>{item.hint}</span></span>
              {i === index && <kbd>↵</kbd>}
            </button>
          ))}
        </div>
        <div className="palette-foot mono">↑↓ 选择 · Enter 执行 · Ctrl+K 随时唤醒 · 本地指令不上传</div>
      </div>
    </div>
  );
}
