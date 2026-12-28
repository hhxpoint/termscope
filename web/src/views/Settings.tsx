import { useState } from 'react';
import type { AppInfo } from '../types';
import type { ToastKind } from '../components/Toasts';
import { isTauri, setAutostart } from '../api';
import { IconCheck, IconCopy } from '../components/Icons';

interface SettingsProps {
  info: AppInfo;
  setInfo: (info: AppInfo) => void;
  pushToast: (message: string, kind?: ToastKind) => void;
  theme: 'ember' | 'paper';
  onThemeChange: (theme: 'ember' | 'paper') => void;
}

export function Settings({ info, setInfo, pushToast, theme, onThemeChange }: SettingsProps) {
  const [fontSize, setFontSize] = useState(() => Number(localStorage.getItem('termscope_term_font') ?? 13) || 13);
  const [busy, setBusy] = useState(false);
  const [showToken, setShowToken] = useState(false);
  const [copied, setCopied] = useState<string | null>(null);

  const base = info.api_base || `http://127.0.0.1:${info.port || 47921}`;
  const curlExample = `curl -s -H "Authorization: Bearer ${info.token}" ${base}/api/health`;

  const copy = async (key: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(key);
      window.setTimeout(() => setCopied((previous) => (previous === key ? null : previous)), 1600);
    } catch {
      pushToast('复制失败，请手动选择文本复制', 'warning');
    }
  };

  const toggleAutostart = async (next: boolean) => {
    if (!isTauri()) {
      pushToast('开机自启仅在桌面应用内可用（当前为浏览器开发模式）', 'info');
      return;
    }
    setBusy(true);
    try {
      const actual = await setAutostart(next);
      setInfo({ ...info, autostart: actual });
      pushToast(actual ? '已开启开机自启：登录后自动启动并最小化到托盘' : '已关闭开机自启', 'success');
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), 'error');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="view">
      <header className="view-header">
        <div>
          <h1>设置</h1>
          <p>桌面集成、本地 API 与安全配置。</p>
        </div>
        <div className="header-meta">
          <span className={`status-pill ${info.elevated ? 'warn' : 'muted'}`}>
            {info.elevated ? '管理员权限' : '标准用户权限'}
          </span>
          <span className="mono muted">v{info.version}</span>
        </div>
      </header>

      <div className="settings-grid">
        <section className="panel settings-card">
          <div className="panel-head">
            <h2>外观与主题</h2>
            <span className="panel-hint">跨窗口实时同步</span>
          </div>
          <div className="theme-choice-grid">
            <button className={`theme-swatch ember ${theme === 'ember' ? 'active' : ''}`} onClick={() => onThemeChange('ember')}>
              <span className="swatch-preview"><i /><i /><i /></span>
              <strong>暖铜 Ember</strong>
              <span>深烘铜棕底色 · 琥珀强调 · 适合长时间盯盘</span>
            </button>
            <button className={`theme-swatch paper ${theme === 'paper' ? 'active' : ''}`} onClick={() => onThemeChange('paper')}>
              <span className="swatch-preview"><i /><i /><i /></span>
              <strong>暖纸 Paper</strong>
              <span>宣纸暖白底色 · 朱砂点缀 · 适合明亮环境阅读</span>
            </button>
          </div>
          <div className="setting-row font-size-row">
            <div>
              <div className="setting-title">终端字号</div>
              <div className="setting-desc">实时作用于当前已打开的终端窗格，并保存为新会话默认字号。</div>
            </div>
            <div className="segmented">
              {[12, 13, 14, 15].map((size) => (
                <button
                  key={size}
                  className={fontSize === size ? 'active' : ''}
                  onClick={() => {
                    setFontSize(size);
                    localStorage.setItem('termscope_term_font', String(size));
                    window.dispatchEvent(new CustomEvent('termscope:font', { detail: size }));
                  }}
                >
                  {size}px
                </button>
              ))}
            </div>
          </div>
        </section>

        <section className="panel settings-card">
          <div className="panel-head">
            <h2>键盘与效率</h2>
            <span className="panel-hint">全键盘可达</span>
          </div>
          <div className="shortcut-list">
            <div><kbd>Ctrl</kbd> + <kbd>K</kbd><span>唤醒全局指令台，检索页面、工作区与进程</span></div>
            <div><kbd>↑</kbd> <kbd>↓</kbd> + <kbd>Enter</kbd><span>在指令台中选择并执行命令</span></div>
            <div><kbd>Esc</kbd><span>关闭指令台、工作区编辑器或确认弹窗</span></div>
            <div><kbd>Enter</kbd><span>在广播编辑器中立即向目标会话发送命令</span></div>
          </div>
        </section>

        <section className="panel settings-card">
          <div className="panel-head">
            <h2>开机自启</h2>
            <span className="panel-hint">HKCU Run</span>
          </div>
          <div className="setting-row">
            <div>
              <div className="setting-title">随 Windows 登录自动启动</div>
              <div className="setting-desc">
                写入当前用户的启动项；后台以 <span className="mono">--minimized</span> 启动并隐藏到系统托盘，实时采样与本地 API 持续可用。关闭按钮始终只是隐藏到托盘，退出请使用托盘菜单。
              </div>
            </div>
            <button
              className={`switch ${info.autostart ? 'on' : ''}`}
              role="switch"
              aria-checked={info.autostart}
              aria-label="开机自启"
              disabled={busy}
              onClick={() => toggleAutostart(!info.autostart)}
            >
              <span className="switch-knob" />
            </button>
          </div>
          {!isTauri() && <div className="setting-note">当前为浏览器开发模式，开关仅在桌面应用中生效。</div>}
          {info.minimized && <div className="setting-note">本次启动通过 --minimized 最小化到托盘。</div>}
        </section>

        <section className="panel settings-card">
          <div className="panel-head">
            <h2>本地 API</h2>
            <span className={`status-pill ${info.api_bound ? 'ok' : 'danger'}`}>
              {info.api_bound ? '运行中' : '未绑定端口'}
            </span>
          </div>
          <dl className="kv settings-kv">
            <dt>服务地址</dt>
            <dd className="mono">
              {base}
              <button className="icon-btn inline" title="复制地址" onClick={() => copy('base', base)}>
                {copied === 'base' ? <IconCheck size={14} /> : <IconCopy size={14} />}
              </button>
            </dd>
            <dt>访问令牌</dt>
            <dd className="mono token-row">
              <span className="ellipsis">{showToken ? info.token : '•'.repeat(Math.min(32, info.token.length || 16))}</span>
              <button className="btn xs ghost" onClick={() => setShowToken((value) => !value)}>
                {showToken ? '隐藏' : '显示'}
              </button>
              <button className="icon-btn inline" title="复制令牌" onClick={() => copy('token', info.token)}>
                {copied === 'token' ? <IconCheck size={14} /> : <IconCopy size={14} />}
              </button>
            </dd>
            <dt>配置文件</dt>
            <dd className="mono break">{info.config_path || '（浏览器模式）'}</dd>
          </dl>
          <div className="code-block">
            <div className="code-head">
              <span>Agent / 脚本调用示例</span>
              <button className="btn xs ghost" onClick={() => copy('curl', curlExample)}>
                {copied === 'curl' ? <IconCheck size={13} /> : <IconCopy size={13} />}
                {copied === 'curl' ? '已复制' : '复制'}
              </button>
            </div>
            <code>{curlExample}</code>
          </div>
          <div className="setting-desc">
            所有接口仅监听 127.0.0.1，除 <span className="mono">/api/health</span> 外均需令牌。终端与进程管理接口：
            <span className="mono"> /api/terminals</span>、<span className="mono">/api/terminals/&#123;id&#125;/stream</span>、
            <span className="mono"> /api/processes/&#123;pid&#125;/kill</span> 等，详见 README。
          </div>
        </section>

        <section className="panel settings-card">
          <div className="panel-head">
            <h2>安全护栏</h2>
          </div>
          <ul className="check-list">
            <li>关键系统进程（System、csrss、lsass、winlogon 等）硬保护，任何接口都无法结束。</li>
            <li>额外通过 Windows <span className="mono">IsProcessCritical</span> 校验，拒绝终止 OS 关键进程。</li>
            <li>结束进程前在同一句柄上比对 PID 与创建时间，防止 PID 复用误杀。</li>
            <li>集群/终端会话关闭时按进程树由深到浅回收，并遵守同一套安全策略。</li>
            <li>API 令牌常量时间比较，保存在 <span className="mono">%APPDATA%\TermScope\config.json</span>。</li>
          </ul>
        </section>

        <section className="panel settings-card">
          <div className="panel-head">
            <h2>关于 TermScope</h2>
          </div>
          <dl className="kv settings-kv">
            <dt>版本</dt>
            <dd className="mono">{info.version}</dd>
            <dt>运行模式</dt>
            <dd>{isTauri() ? '桌面应用（Tauri 2）' : '浏览器开发模式（Vite）'}</dd>
            <dt>采集通道</dt>
            <dd>独立采样线程 · WebSocket 实时推送</dd>
            <dt>开源协议</dt>
            <dd>MIT</dd>
          </dl>
        </section>
      </div>
    </div>
  );
}
