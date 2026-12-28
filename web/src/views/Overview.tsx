import type { TerminalInfo } from '../types';
import type { HistoryPoint } from '../App';
import { Sparkline } from '../components/Sparkline';
import {
  formatBytes,
  formatClock,
  formatMiB,
  formatPercent,
  formatUptime,
  percentOf,
  truncate,
} from '../format';
import type { Snapshot } from '../types';

interface OverviewProps {
  snapshot: Snapshot | null;
  history: HistoryPoint[];
  terminals: TerminalInfo[];
  live: boolean;
  alertCount: number;
  onOpenProcesses: (filter?: string) => void;
  onOpenTerminals: () => void;
  onOpenInsights: () => void;
  onLaunchFirstWorkspace: () => void;
}

export function Overview({ snapshot, history, terminals, live, alertCount, onOpenProcesses, onOpenTerminals, onOpenInsights, onLaunchFirstWorkspace }: OverviewProps) {
  if (!snapshot) {
    return (
      <div className="view">
        <header className="view-header">
          <div>
            <h1>总览</h1>
            <p>正在等待第一个采样点…</p>
          </div>
        </header>
        <div className="empty-state">
          <div className="spinner" />
          <span>TermScope 正在采集系统指标（首次采样约需 0.5 秒）</span>
        </div>
      </div>
    );
  }

  const { system, processes } = snapshot;
  const memPct = percentOf(system.mem_used_bytes, system.mem_total_bytes);
  const runningTerminals = terminals.filter((terminal) => terminal.status === 'running').length;
  const topProcesses = [...processes].sort((a, b) => b.cpu_percent - a.cpu_percent || a.pid - b.pid).slice(0, 8);
  const maxProcessCpu = Math.max(1, ...topProcesses.map((process) => process.cpu_percent));
  const networks = [...system.networks]
    .sort((a, b) => b.total_received_bytes + b.total_transmitted_bytes - (a.total_received_bytes + a.total_transmitted_bytes))
    .slice(0, 5);
  const gpuMax = system.gpus.reduce((max, gpu) => Math.max(max, gpu.utilization_percent), 0);
  const pressure = Math.round(Math.min(100, 0.45 * system.cpu_percent + 0.35 * memPct + 0.2 * gpuMax));
  const pressureLabel = pressure >= 80 ? '高压运行' : pressure >= 50 ? '中度负载' : '从容稳定';
  const pressureTone = pressure >= 80 ? 'high' : pressure >= 50 ? 'mid' : 'calm';

  return (
    <div className="view">
      <header className="view-header">
        <div>
          <h1>总览</h1>
          <p>
            {system.hostname ?? '未知主机'} · {system.os_version ?? 'Windows'} · 运行 {formatUptime(system.uptime_secs)}
          </p>
        </div>
        <div className="header-meta">
          <span className={`status-pill ${live ? 'ok' : 'warn'}`}>{live ? '实时' : '重连中'}</span>
          <span className="mono muted">采样 #{snapshot.seq} · {formatClock(snapshot.taken_at_ms)}</span>
        </div>
      </header>

      <section className={`pressure-band tone-${pressureTone}`}>
        <div className="pressure-gauge">
          <div className="pressure-score mono">{pressure}</div>
          <span>综合负载指数</span>
        </div>
        <div className="pressure-copy">
          <div className="pressure-title"><strong>{pressureLabel}</strong><span className="eyebrow">THERMAL &amp; COMPUTE PRESSURE</span></div>
          <p>按 CPU 45%、内存 35%、GPU 20% 加权评估当前算力压力；持续超阈值情况可在「资源洞察」配置自动告警。</p>
        </div>
        <div className="pressure-actions">
          {alertCount > 0 && <button className="btn sm danger-ghost" onClick={onOpenInsights}>{alertCount} 条告警记录</button>}
          <button className="btn sm ghost" onClick={onOpenInsights}>趋势与告警</button>
          <button className="btn sm ghost" onClick={onLaunchFirstWorkspace}>一键工作区</button>
          <button className="btn sm primary" onClick={onOpenTerminals}>进入多终端</button>
        </div>
      </section>

      <section className="stats-grid">
        <article className="stat-card">
          <div className="stat-head">
            <span className="stat-label">CPU 占用</span>
            <span className="stat-tag">{system.cpu_count} 逻辑核心</span>
          </div>
          <div className="stat-value">{formatPercent(system.cpu_percent)}</div>
          <Sparkline values={history.map((point) => point.cpu)} color="#f29f58" max={100} />
        </article>
        <article className="stat-card">
          <div className="stat-head">
            <span className="stat-label">内存占用</span>
            <span className="stat-tag">{formatBytes(system.mem_total_bytes)} 总量</span>
          </div>
          <div className="stat-value">{formatPercent(memPct)}</div>
          <Sparkline values={history.map((point) => point.mem)} color="#e9c46a" max={100} />
          <div className="stat-sub">
            {formatBytes(system.mem_used_bytes)} 已用 · {formatBytes(system.mem_available_bytes)} 可用
          </div>
        </article>
        <article className="stat-card">
          <div className="stat-head">
            <span className="stat-label">进程</span>
            <span className="stat-tag">实时枚举</span>
          </div>
          <div className="stat-value">{system.process_count}</div>
          <div className="stat-sub">
            最高 CPU：{topProcesses[0] ? `${truncate(topProcesses[0].name, 20)} (${formatPercent(topProcesses[0].cpu_percent)})` : '—'}
          </div>
          <button className="link-btn" onClick={() => onOpenProcesses()}>
            查看全部进程 →
          </button>
        </article>
        <article className="stat-card">
          <div className="stat-head">
            <span className="stat-label">终端会话</span>
            <span className="stat-tag">ConPTY</span>
          </div>
          <div className="stat-value">{runningTerminals}</div>
          <div className="stat-sub">运行中 / 共 {terminals.length} 个会话</div>
          <button className="link-btn" onClick={onOpenTerminals}>
            进入终端管理 →
          </button>
        </article>
      </section>

      {system.gpus.length > 0 && (
        <section className="gpu-grid">
          {system.gpus.map((gpu) => {
            const vramPct = percentOf(gpu.dedicated_used_bytes, gpu.dedicated_video_memory_bytes);
            return (
              <article className="panel gpu-card" key={gpu.luid || gpu.index}>
                <div className="gpu-head">
                  <div className="gpu-title">
                    <span className={`vendor-badge vendor-${gpu.vendor.toLowerCase()}`}>{gpu.vendor}</span>
                    <span className="gpu-name ellipsis" title={gpu.name}>
                      {gpu.name}
                    </span>
                  </div>
                  <span className="gpu-util mono">{formatPercent(gpu.utilization_percent)}</span>
                </div>
                <div className="gpu-engines">
                  {gpu.engines.length > 0 ? (
                    gpu.engines.slice(0, 5).map((engine) => (
                      <div className="gpu-engine" key={engine.name}>
                        <span className="engine-label">{engine.name}</span>
                        <span className="engine-bar">
                          <span
                            className={engine.utilization_percent > 80 ? 'hot' : ''}
                            style={{ width: `${Math.min(100, engine.utilization_percent)}%` }}
                          />
                        </span>
                        <span className="mono engine-val">{formatPercent(engine.utilization_percent, 0)}</span>
                      </div>
                    ))
                  ) : (
                    <div className="gpu-idle muted">引擎空闲</div>
                  )}
                </div>
                <div className="gpu-vram">
                  <div className="vram-head">
                    <span>专用显存</span>
                    <span className="mono">
                      {formatBytes(gpu.dedicated_used_bytes)} / {formatBytes(gpu.dedicated_video_memory_bytes)}
                    </span>
                  </div>
                  <div className="bar">
                    <span style={{ width: `${Math.min(100, vramPct)}%` }} className={vramPct > 90 ? 'danger' : ''} />
                  </div>
                  <div className="vram-foot muted">
                    共享 {formatBytes(gpu.shared_used_bytes)} / {formatBytes(gpu.shared_system_memory_bytes)} · 提交{' '}
                    {formatBytes(gpu.total_committed_bytes)}
                  </div>
                </div>
              </article>
            );
          })}
        </section>
      )}

      <section className="overview-grid">
        <div className="panel cores-panel">
          <div className="panel-head">
            <h2>CPU 各核心</h2>
            <span className="panel-hint">{system.cpu_count} 线程</span>
          </div>
          <div className="core-grid">
            {system.per_core_percent.map((value, index) => (
              <div className="core-cell" key={index}>
                <div className="core-bar">
                  <div
                    className={`core-fill ${value > 80 ? 'hot' : value > 50 ? 'warm' : ''}`}
                    style={{ height: `${Math.max(3, Math.min(100, value))}%` }}
                  />
                </div>
                <span className="core-label mono">{index}</span>
                <span className="core-value mono">{Math.round(value)}%</span>
              </div>
            ))}
          </div>
        </div>

        <div className="panel top-panel">
          <div className="panel-head">
            <h2>CPU 占用最高的进程</h2>
            <button className="link-btn" onClick={() => onOpenProcesses()}>
              全部 →
            </button>
          </div>
          <div className="mini-table">
            {topProcesses.map((process) => (
              <button
                key={process.pid}
                className="mini-row"
                onClick={() => onOpenProcesses(String(process.pid))}
                title={`点击查看 ${process.name} 的详情`}
              >
                <span className="mini-name">
                  <span className="mono muted">#{process.pid}</span>
                  <span className="ellipsis">{process.name}</span>
                </span>
                <span className="mini-bar">
                  <span style={{ width: `${(process.cpu_percent / maxProcessCpu) * 100}%` }} />
                </span>
                <span className="mini-cpu mono">{formatPercent(process.cpu_percent)}</span>
                <span className="mini-mem mono">{formatMiB(process.memory_bytes)} MiB</span>
              </button>
            ))}
          </div>
        </div>

        <div className="side-stack">
          <div className="panel">
            <div className="panel-head">
              <h2>磁盘</h2>
            </div>
            <div className="disk-list">
              {system.disks.map((disk) => {
                const used = percentOf(disk.total_bytes - disk.available_bytes, disk.total_bytes);
                return (
                  <div className="disk-item" key={disk.mount_point}>
                    <div className="disk-head">
                      <span className="disk-mount mono">{disk.mount_point}</span>
                      <span className="disk-name ellipsis">{truncate(disk.name, 18)}</span>
                      <span className="disk-pct mono">{formatPercent(used, 0)}</span>
                    </div>
                    <div className="bar">
                      <span style={{ width: `${Math.min(100, used)}%` }} className={used > 90 ? 'danger' : ''} />
                    </div>
                    <div className="disk-foot muted">
                      {formatBytes(disk.total_bytes - disk.available_bytes)} 已用 · {formatBytes(disk.available_bytes)} 可用 · {disk.file_system}
                      {disk.removable ? ' · 可移动' : ''}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>

          <div className="panel">
            <div className="panel-head">
              <h2>网络累计流量</h2>
            </div>
            <div className="net-list">
              {networks.map((network) => (
                <div className="net-row" key={network.interface}>
                  <span className="net-name ellipsis" title={network.interface}>
                    {truncate(network.interface, 22)}
                  </span>
                  <span className="mono down">↓ {formatBytes(network.total_received_bytes)}</span>
                  <span className="mono up">↑ {formatBytes(network.total_transmitted_bytes)}</span>
                </div>
              ))}
            </div>
          </div>

          <div className="panel">
            <div className="panel-head">
              <h2>系统信息</h2>
            </div>
            <dl className="kv">
              <dt>交换区</dt>
              <dd className="mono">
                {formatBytes(system.swap_used_bytes)} / {formatBytes(system.swap_total_bytes)}
              </dd>
              <dt>主机名</dt>
              <dd className="mono">{system.hostname ?? '—'}</dd>
              <dt>系统版本</dt>
              <dd className="ellipsis" title={system.os_version ?? ''}>
                {system.os_version ?? '—'}
              </dd>
            </dl>
          </div>
        </div>
      </section>
    </div>
  );
}
