import { useEffect, useMemo, useRef, useState } from 'react';
import type { AlertMetric, AlertRule } from '../alerts';
import { metricLabel } from '../alerts';
import type { AlertEvent } from '../alerts';
import type { HistoryPoint } from '../App';
import { TimeSeriesChart } from '../components/TimeSeriesChart';
import { formatBytes, formatClock, formatPercent } from '../format';
import type { Snapshot } from '../types';
import type { ToastKind } from '../components/Toasts';
import { IconClose, IconPlus, IconPulse } from '../components/Icons';

interface InsightsProps {
  snapshot: Snapshot | null;
  history: HistoryPoint[];
  rules: AlertRule[];
  onRulesChange: (rules: AlertRule[]) => void;
  events: AlertEvent[];
  onClearEvents: () => void;
  pushToast: (message: string, kind?: ToastKind) => void;
}

interface ChurnItem {
  id: string;
  kind: 'start' | 'exit';
  name: string;
  pid: number;
  at: number;
}

function percentile(values: number[], ratio: number): number {
  if (values.length === 0) return 0;
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.floor((sorted.length - 1) * ratio))];
}

function downloadCsv(history: HistoryPoint[]): void {
  const rows = [
    ['timestamp', 'cpu_percent', 'memory_percent', 'gpu_percent', 'gpu_mem_percent'],
    ...history.map((p) => [new Date(p.time).toISOString(), p.cpu.toFixed(2), p.mem.toFixed(2), p.gpu.toFixed(2), p.gpuMem.toFixed(2)]),
  ];
  const csv = '﻿' + rows.map((row) => row.join(',')).join('\r\n');
  const url = URL.createObjectURL(new Blob([csv], { type: 'text/csv;charset=utf-8' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = `termscope-history-${Date.now()}.csv`;
  a.click();
  URL.revokeObjectURL(url);
}

export function Insights({ snapshot, history, rules, onRulesChange, events, onClearEvents, pushToast }: InsightsProps) {
  const [metric, setMetric] = useState<AlertMetric>('cpu');
  const [threshold, setThreshold] = useState(90);
  const [sustain, setSustain] = useState(10);
  const [name, setName] = useState('');
  const [churn, setChurn] = useState<ChurnItem[]>([]);
  const prevPids = useRef<Map<number, string> | null>(null);

  useEffect(() => {
    if (!snapshot) return;
    const next = new Map(snapshot.processes.map((p) => [p.pid, p.name]));
    const prev = prevPids.current;
    prevPids.current = next;
    if (!prev) return;
    const changes: ChurnItem[] = [];
    for (const [pid, pname] of next) {
      if (!prev.has(pid)) changes.push({ id: `s-${pid}-${snapshot.seq}`, kind: 'start', name: pname, pid, at: snapshot.taken_at_ms });
    }
    for (const [pid, pname] of prev) {
      if (!next.has(pid)) changes.push({ id: `e-${pid}-${snapshot.seq}`, kind: 'exit', name: pname, pid, at: snapshot.taken_at_ms });
    }
    if (changes.length > 0) setChurn((old) => [...changes.reverse(), ...old].slice(0, 14));
  }, [snapshot]);

  const stats = useMemo(() => {
    const cpu = history.map((p) => p.cpu);
    const mem = history.map((p) => p.mem);
    const gpu = history.map((p) => p.gpu);
    const mean = (arr: number[]) => (arr.length ? arr.reduce((a, b) => a + b, 0) / arr.length : 0);
    return { cpuP50: percentile(cpu, 0.5), cpuP95: percentile(cpu, 0.95), cpuAvg: mean(cpu), memP95: percentile(mem, 0.95), gpuMax: gpu.length ? Math.max(...gpu) : 0 };
  }, [history]);

  const cores = snapshot?.system.per_core_percent ?? [];
  const coreMean = cores.length ? cores.reduce((a, b) => a + b, 0) / cores.length : 0;
  const imbalance = cores.length ? Math.sqrt(cores.reduce((acc, v) => acc + (v - coreMean) ** 2, 0) / cores.length) : 0;
  const coresSorted = [...cores].sort((a, b) => b - a);

  const addRule = () => {
    if (threshold < 1 || threshold > 100 || sustain < 1 || sustain > 120) {
      pushToast('阈值需在 1–100% 之间，持续时间需为 1–120 次采样', 'warning');
      return;
    }
    const next: AlertRule = {
      id: `rule-${Date.now()}`,
      name: name.trim() || `${metricLabel(metric)} 高于 ${threshold}%`,
      metric,
      threshold,
      sustainSamples: sustain,
      enabled: true,
    };
    onRulesChange([...rules, next]);
    setName('');
    pushToast(`已启用告警规则「${next.name}」`, 'success');
  };

  const applyPreset = (preset: AlertMetric, th: number, dur: number) => {
    setMetric(preset);
    setThreshold(th);
    setSustain(dur);
  };

  return (
    <div className="view insights-view">
      <header className="view-header">
        <div>
          <span className="eyebrow">OBSERVABILITY · MULTI-METRIC</span>
          <h1>资源洞察与告警</h1>
          <p>把瞬时占用转化为分布特征、负载偏斜与持续阈值事件；告警引擎由单窗口租约去重，跨窗口共享规则与事件。</p>
        </div>
        <div className="toolbar">
          <button className="btn ghost" onClick={() => downloadCsv(history)} disabled={history.length === 0}>导出历史 CSV</button>
          <span className="status-pill ok">窗口 {history.length} 点</span>
        </div>
      </header>

      <section className="insight-kpi-grid">
        {[
          { label: 'CPU 均值', value: formatPercent(stats.cpuAvg), sub: `P50 ${formatPercent(stats.cpuP50)} · 稳态基线`, tone: 'amber' },
          { label: 'CPU P95 分位', value: formatPercent(stats.cpuP95), sub: '衡量短时峰值与尾延迟压力', tone: 'coral' },
          { label: '内存 P95 分位', value: formatPercent(stats.memP95), sub: '持续高位比单点尖刺更关键', tone: 'gold' },
          { label: 'GPU 峰值', value: formatPercent(stats.gpuMax), sub: `核心离散度 σ = ${imbalance.toFixed(1)}%`, tone: 'jade' },
        ].map((item) => (
          <article className={`panel insight-kpi tone-${item.tone}`} key={item.label}>
            <span className="stat-label">{item.label}</span>
            <strong className="stat-value">{item.value}</strong>
            <span className="stat-sub">{item.sub}</span>
          </article>
        ))}
      </section>

      <section className="panel insight-chart-panel">
        <div className="panel-head">
          <div>
            <h2>多维资源时间序列</h2>
            <span className="panel-hint">点击图例切换曲线 · 最近 180 秒滚动窗口</span>
          </div>
          <span className="mono muted">GPU MAX {formatPercent(Math.max(0, ...history.map((p) => p.gpu)), 0)}</span>
        </div>
        <TimeSeriesChart history={history} />
      </section>

      <section className="insights-middle-grid">
        <article className="panel core-distribution">
          <div className="panel-head">
            <div>
              <h2>核心负载分布</h2>
              <span className="panel-hint">从高到低排序，识别单核瓶颈与调度偏斜</span>
            </div>
            <span className="status-pill muted">σ {imbalance.toFixed(1)}</span>
          </div>
          <div className="core-rank-list">
            {coresSorted.map((value, i) => (
              <div className="core-rank-row" key={i}>
                <span className="mono muted">T{i.toString().padStart(2, '0')}</span>
                <div className="core-rank-track"><span style={{ width: `${Math.min(100, value)}%` }} className={value > 85 ? 'hot' : value > 55 ? 'warm' : ''} /></div>
                <span className="mono">{value.toFixed(0)}%</span>
              </div>
            ))}
          </div>
        </article>

        <article className="panel alert-rules-card">
          <div className="panel-head">
            <div>
              <h2>持续阈值告警</h2>
              <span className="panel-hint">连续越限才触发，60 秒冷却抑制告警风暴</span>
            </div>
            <span className="status-pill warn">{rules.filter((r) => r.enabled).length} 启用</span>
          </div>
          <div className="preset-row">
            <button className="chip-btn" onClick={() => applyPreset('cpu', 90, 10)}>CPU 90% · 10s</button>
            <button className="chip-btn" onClick={() => applyPreset('memory', 95, 15)}>内存 95% · 15s</button>
            <button className="chip-btn" onClick={() => applyPreset('gpu', 95, 15)}>GPU 95% · 15s</button>
          </div>
          <div className="alert-form">
            <select className="input" value={metric} onChange={(e) => setMetric(e.target.value as AlertMetric)}>
              <option value="cpu">CPU 总占用</option>
              <option value="memory">内存占用率</option>
              <option value="gpu">GPU 峰值占用</option>
            </select>
            <label className="compact-field"><span>阈值 %</span><input className="input" type="number" min={1} max={100} value={threshold} onChange={(e) => setThreshold(Number(e.target.value))} /></label>
            <label className="compact-field"><span>持续采样</span><input className="input" type="number" min={1} max={120} value={sustain} onChange={(e) => setSustain(Number(e.target.value))} /></label>
            <input className="input alert-name-input" value={name} onChange={(e) => setName(e.target.value)} placeholder="规则名称（可选）" />
            <button className="btn primary" onClick={addRule}><IconPlus size={14} />添加规则</button>
          </div>
          <div className="rule-list">
            {rules.map((rule) => (
              <div className="rule-item" key={rule.id}>
                <div className="rule-info">
                  <strong>{rule.name}</strong>
                  <span className="muted mono">{metricLabel(rule.metric)} ≥ {rule.threshold}% · {rule.sustainSamples} 次</span>
                </div>
                <button className={`switch small ${rule.enabled ? 'on' : ''}`} role="switch" aria-checked={rule.enabled} onClick={() => onRulesChange(rules.map((r) => r.id === rule.id ? { ...r, enabled: !r.enabled } : r))}><span className="switch-knob" /></button>
                <button className="icon-btn" title="删除规则" onClick={() => onRulesChange(rules.filter((r) => r.id !== rule.id))}><IconClose size={14} /></button>
              </div>
            ))}
          </div>
        </article>
      </section>

      <section className="insights-bottom-grid">
        <article className="panel">
          <div className="panel-head">
            <h2>实时告警事件</h2>
            {events.length > 0 && <button className="link-btn" onClick={onClearEvents}>清空记录</button>}
          </div>
          {events.length === 0 ? (
            <div className="insight-empty"><IconPulse size={24} /><span>当前无越限事件；规则会在全局采样流上持续守护。</span></div>
          ) : (
            <div className="event-list">
              {events.slice(0, 10).map((event) => (
                <div className="event-row" key={event.id}>
                  <span className="event-mark" />
                  <div><strong>{event.message}</strong><span className="muted mono">{formatClock(event.triggeredAt)} · 规则 {event.ruleId.slice(0, 14)}</span></div>
                </div>
              ))}
            </div>
          )}
        </article>

        <article className="panel">
          <div className="panel-head">
            <h2>进程生灭流</h2>
            <span className="panel-hint">相邻快照 PID 差分 · 非 ETW 事件</span>
          </div>
          {churn.length === 0 ? (
            <div className="insight-empty"><span>监听快照差分中；新进程启动或退出时将自动记录。</span></div>
          ) : (
            <div className="churn-list">
              {churn.slice(0, 10).map((item) => (
                <div className="churn-row" key={item.id}>
                  <span className={`churn-badge ${item.kind}`}>{item.kind === 'start' ? '启动' : '退出'}</span>
                  <span className="ellipsis">{item.name}</span>
                  <span className="mono muted">#{item.pid}</span>
                  <span className="mono muted">{formatClock(item.at)}</span>
                </div>
              ))}
            </div>
          )}
          {snapshot && <div className="panel-foot-note">当前交换区：{formatBytes(snapshot.system.swap_used_bytes)} / {formatBytes(snapshot.system.swap_total_bytes)}</div>}
        </article>
      </section>
    </div>
  );
}
