import { useId, useMemo, useState } from 'react';
import type { HistoryPoint } from '../App';
import { formatClock } from '../format';

export interface SeriesDef {
  key: 'cpu' | 'mem' | 'gpu' | 'gpuMem';
  label: string;
  color: string;
}

const SERIES: SeriesDef[] = [
  { key: 'cpu', label: 'CPU 占用', color: '#f29f58' },
  { key: 'mem', label: '内存占用', color: '#e76f51' },
  { key: 'gpu', label: 'GPU 峰值', color: '#83bfa3' },
  { key: 'gpuMem', label: '显存占用', color: '#e9c46a' },
];

export function TimeSeriesChart({ history, compact = false }: { history: HistoryPoint[]; compact?: boolean }) {
  const [visible, setVisible] = useState<Record<SeriesDef['key'], boolean>>({
    cpu: true,
    mem: true,
    gpu: true,
    gpuMem: false,
  });
  const uid = useId().replace(/:/g, '');
  const width = 860;
  const height = compact ? 230 : 280;
  const pad = { l: 44, r: 18, t: 18, b: 32 };
  const data = history.length > 0 ? history.slice(-180) : [];

  const paths = useMemo(() => {
    const innerW = width - pad.l - pad.r;
    const innerH = height - pad.t - pad.b;
    return SERIES.map((series) => {
      const coords = data.map((point, index) => {
        const x = pad.l + (data.length <= 1 ? innerW : (index / (data.length - 1)) * innerW);
        const y = pad.t + innerH - (Math.min(100, Math.max(0, point[series.key])) / 100) * innerH;
        return [x, y] as const;
      });
      const line = coords.map(([x, y], index) => `${index === 0 ? 'M' : 'L'}${x.toFixed(1)},${y.toFixed(1)}`).join(' ');
      const area = coords.length
        ? `${line} L${coords[coords.length - 1][0].toFixed(1)},${pad.t + innerH} L${coords[0][0].toFixed(1)},${pad.t + innerH} Z`
        : '';
      return { series, line, area };
    });
  }, [data, height]);

  const startLabel = data[0] ? formatClock(data[0].time) : '—';
  const endLabel = data[data.length - 1] ? formatClock(data[data.length - 1].time) : '—';

  return (
    <div className="timeseries-wrap">
      <div className="timeseries-legend">
        {SERIES.map((series) => (
          <button
            key={series.key}
            className={`legend-chip ${visible[series.key] ? 'on' : ''}`}
            onClick={() => setVisible((prev) => ({ ...prev, [series.key]: !prev[series.key] }))}
          >
            <span className="legend-dot" style={{ background: series.color }} />
            {series.label}
            <strong className="mono">
              {data.length > 0 && visible[series.key] ? `${data[data.length - 1][series.key].toFixed(1)}%` : ''}
            </strong>
          </button>
        ))}
      </div>
      <svg className="timeseries-svg" viewBox={`0 0 ${width} ${height}`} role="img" aria-label="CPU、内存与GPU实时历史曲线">
        <defs>
          {SERIES.map((s) => (
            <linearGradient key={s.key} id={`${uid}-${s.key}`} x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" stopColor={s.color} stopOpacity="0.26" />
              <stop offset="100%" stopColor={s.color} stopOpacity="0.01" />
            </linearGradient>
          ))}
        </defs>
        {[0, 25, 50, 75, 100].map((value) => {
          const y = pad.t + (height - pad.t - pad.b) * (1 - value / 100);
          return (
            <g key={value}>
              <line x1={pad.l} x2={width - pad.r} y1={y} y2={y} className="chart-grid" />
              <text x={pad.l - 8} y={y + 4} textAnchor="end" className="chart-tick mono">{value}%</text>
            </g>
          );
        })}
        {paths.map(({ series, line, area }) =>
          visible[series.key] && line ? (
            <g key={series.key}>
              <path d={area} fill={`url(#${uid}-${series.key})`} />
              <path d={line} fill="none" stroke={series.color} strokeWidth="2.1" strokeLinejoin="round" strokeLinecap="round" />
            </g>
          ) : null,
        )}
        <text x={pad.l} y={height - 8} className="chart-tick mono">{startLabel}</text>
        <text x={width / 2} y={height - 8} textAnchor="middle" className="chart-tick">最近 {data.length} 个采样点 · 1 Hz</text>
        <text x={width - pad.r} y={height - 8} textAnchor="end" className="chart-tick mono">{endLabel}</text>
      </svg>
    </div>
  );
}
