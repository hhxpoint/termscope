import type { AppInfo } from '../types';
import type { ViewKey } from '../App';
import { openNewWindow } from '../api';
import {
  IconOverview,
  IconPlus,
  IconProcesses,
  IconSettings,
  IconShield,
  IconTerminal,
} from './Icons';

interface SidebarProps {
  view: ViewKey;
  onNavigate: (view: ViewKey) => void;
  info: AppInfo;
  live: boolean;
  terminalCount: number;
}

const NAV: { key: ViewKey; label: string; hint: string; Icon: typeof IconOverview }[] = [
  { key: 'overview', label: '总览', hint: '实时系统指标', Icon: IconOverview },
  { key: 'processes', label: '进程', hint: '查看与安全结束', Icon: IconProcesses },
  { key: 'terminals', label: '终端', hint: '多会话管理', Icon: IconTerminal },
  { key: 'settings', label: '设置', hint: '开机自启与 API', Icon: IconSettings },
];

export function Sidebar({ view, onNavigate, info, live, terminalCount }: SidebarProps) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <span className="brand-mark" aria-hidden="true">
          <svg viewBox="0 0 16 16" width="30" height="30">
            <rect x="0.5" y="0.5" width="15" height="15" rx="2.6" fill="#0e1726" stroke="rgba(45,212,191,.5)" />
            <path
              d="M4 5l3 3-3 3"
              stroke="#2dd4bf"
              strokeWidth="1.6"
              fill="none"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
            <path d="M9 11.5h3" stroke="#fbbf24" strokeWidth="1.6" strokeLinecap="round" />
            <rect x="12" y="4" width="2" height="2" rx="0.6" fill="#34d399" />
          </svg>
        </span>
        <div>
          <div className="brand-name">TermScope</div>
          <div className="brand-version">v{info.version} · 驾驶舱</div>
        </div>
      </div>

      <nav className="nav">
        {NAV.map(({ key, label, hint, Icon }) => (
          <button
            key={key}
            className={`nav-item ${view === key ? 'active' : ''}`}
            onClick={() => onNavigate(key)}
            title={hint}
          >
            <Icon size={18} />
            <span className="nav-text">
              <span className="nav-label">{label}</span>
              <span className="nav-hint">{hint}</span>
            </span>
            {key === 'terminals' && terminalCount > 0 && <span className="nav-badge">{terminalCount}</span>}
          </button>
        ))}
        <button
          className="nav-item new-window-btn"
          onClick={() => {
            void openNewWindow().catch((err) => console.error('failed to open a new window', err));
          }}
          title="新建一个 TermScope 窗口（与当前窗口共享同一后端数据）"
        >
          <IconPlus size={18} />
          <span className="nav-text">
            <span className="nav-label">新建窗口</span>
            <span className="nav-hint">多窗口共享后端</span>
          </span>
        </button>
      </nav>

      <div className="sidebar-footer">
        <div className={`live-chip ${live ? 'on' : 'off'}`}>
          <span className="dot" />
          {live ? '实时采样中' : '连接中断，重连中…'}
        </div>
        <div className="priv-chip">
          <IconShield size={14} />
          {info.elevated ? '管理员权限' : '标准用户权限'}
        </div>
        <div className="api-chip mono">{info.port ? `127.0.0.1:${info.port}` : '本地 API'}</div>
      </div>
    </aside>
  );
}
