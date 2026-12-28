import type { AppInfo } from '../types';
import type { ViewKey } from '../App';
import { openNewWindow } from '../api';
import { IconOverview, IconPlus, IconProcesses, IconPulse, IconSettings, IconShield, IconTerminal } from './Icons';

interface SidebarProps {
  view: ViewKey;
  onNavigate: (view: ViewKey) => void;
  info: AppInfo;
  live: boolean;
  terminalCount: number;
  alertCount: number;
}

const NAV: { key: ViewKey; label: string; hint: string; Icon: typeof IconOverview }[] = [
  { key: 'overview', label: '总览', hint: '实时系统指标', Icon: IconOverview },
  { key: 'insights', label: '资源洞察', hint: '趋势分析与告警', Icon: IconPulse },
  { key: 'processes', label: '进程治理', hint: '进程树与安全处置', Icon: IconProcesses },
  { key: 'terminals', label: '多终端协同', hint: '分屏、镜像与工作区', Icon: IconTerminal },
  { key: 'settings', label: '设置中心', hint: '外观、自启与本地 API', Icon: IconSettings },
];

export function Sidebar({ view, onNavigate, info, live, terminalCount, alertCount }: SidebarProps) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <span className="brand-mark" aria-hidden="true">
          <svg viewBox="0 0 20 20" width="34" height="34">
            <rect x="0.75" y="0.75" width="18.5" height="18.5" rx="4.5" fill="#2a1f18" stroke="rgba(242,159,88,.62)" />
            <path d="M5 6.5l3.4 3.4L5 13.3" stroke="#f29f58" strokeWidth="1.8" fill="none" strokeLinecap="round" strokeLinejoin="round" />
            <path d="M10.4 13.5h4.2" stroke="#e9c46a" strokeWidth="1.8" strokeLinecap="round" />
            <circle cx="15" cy="5.5" r="1.4" fill="#83bfa3" />
          </svg>
        </span>
        <div>
          <div className="brand-name">TermScope</div>
          <div className="brand-version">v{info.version} · 暖铜驾驶舱</div>
        </div>
      </div>

      <div className="nav-section-label mono">WORKSPACE · 工作台</div>
      <nav className="nav">
        {NAV.map(({ key, label, hint, Icon }) => (
          <button key={key} className={`nav-item ${view === key ? 'active' : ''}`} onClick={() => onNavigate(key)} title={hint}>
            <Icon size={18} />
            <span className="nav-text"><span className="nav-label">{label}</span><span className="nav-hint">{hint}</span></span>
            {key === 'terminals' && terminalCount > 0 && <span className="nav-badge">{terminalCount}</span>}
            {key === 'insights' && alertCount > 0 && <span className="nav-badge alert">{alertCount}</span>}
          </button>
        ))}
        <div className="nav-divider" />
        <button className="nav-item new-window-btn" onClick={() => { void openNewWindow().catch((err) => console.error('failed to open a new window', err)); }} title="新建一个 TermScope 窗口（共享同一后端）">
          <IconPlus size={18} />
          <span className="nav-text"><span className="nav-label">新建窗口</span><span className="nav-hint">单后端多窗口协同</span></span>
        </button>
      </nav>

      <div className="sidebar-arch-card">
        <div className="mono sidebar-arch-tag">LOCAL-FIRST · RUST</div>
        <div className="sidebar-arch-title">数据不离开本机</div>
        <p>采集、ConPTY 会话与镜像桥接全部在本地回环内闭环。</p>
      </div>

      <div className="sidebar-footer">
        <div className={`live-chip ${live ? 'on' : 'off'}`}><span className="dot" />{live ? '实时采样中' : '连接中断，重连中…'}</div>
        <div className="priv-chip"><IconShield size={14} />{info.elevated ? '管理员权限' : '标准用户权限'}</div>
        <div className="api-chip mono">{info.port ? `127.0.0.1:${info.port}` : '本地 API'}</div>
      </div>
    </aside>
  );
}
