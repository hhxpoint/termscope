interface SparklineProps {
  values: number[];
  color?: string;
  fill?: boolean;
  min?: number;
  max?: number;
  className?: string;
}

export function Sparkline({ values, color = '#2dd4bf', fill = true, min = 0, max, className }: SparklineProps) {
  const width = 100;
  const height = 32;
  const data = values.length > 0 ? values : [0, 0];
  const upper = max ?? Math.max(1, ...data) * 1.15;
  const lower = min;
  const span = Math.max(0.0001, upper - lower);
  const points = data.map((value, index) => {
    const x = data.length === 1 ? width : (index / (data.length - 1)) * width;
    const y = height - ((Math.min(upper, Math.max(lower, value)) - lower) / span) * (height - 3) - 1.5;
    return [x, y] as const;
  });
  const line = points.map(([x, y]) => `${x.toFixed(2)},${y.toFixed(2)}`).join(' ');
  const area = `0,${height} ${line} ${width},${height}`;
  const last = points[points.length - 1];
  return (
    <svg className={`sparkline ${className ?? ''}`} viewBox={`0 0 ${width} ${height}`} preserveAspectRatio="none" aria-hidden="true">
      {fill && <polygon points={area} fill={color} opacity="0.12" />}
      <polyline points={line} fill="none" stroke={color} strokeWidth="1.6" vectorEffect="non-scaling-stroke" strokeLinejoin="round" strokeLinecap="round" />
      {last && <circle cx={last[0]} cy={last[1]} r="1.8" fill={color} vectorEffect="non-scaling-stroke" />}
    </svg>
  );
}
