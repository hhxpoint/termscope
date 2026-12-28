import { useEffect, useRef, type Dispatch, type SetStateAction } from 'react';
import type { Snapshot } from './types';

export type AlertMetric = 'cpu' | 'memory' | 'gpu';

export interface AlertRule {
  id: string;
  name: string;
  metric: AlertMetric;
  threshold: number;
  sustainSamples: number;
  enabled: boolean;
}

export interface AlertEvent {
  id: string;
  ruleId: string;
  ruleName: string;
  metric: AlertMetric;
  value: number;
  threshold: number;
  triggeredAt: number;
  message: string;
}

export const ALERT_RULES_KEY = 'termscope_alert_rules_v1';
export const ALERT_EVENTS_KEY = 'termscope_alert_events_v1';
const LEADER_KEY = 'termscope_alert_leader_v1';

export const DEFAULT_ALERT_RULES: AlertRule[] = [
  { id: 'cpu-saturation', name: 'CPU 持续饱和', metric: 'cpu', threshold: 90, sustainSamples: 10, enabled: true },
  { id: 'memory-pressure', name: '内存高压', metric: 'memory', threshold: 95, sustainSamples: 15, enabled: true },
  { id: 'gpu-saturation', name: 'GPU 持续满载', metric: 'gpu', threshold: 95, sustainSamples: 15, enabled: false },
];

export function metricLabel(metric: AlertMetric): string {
  return metric === 'cpu' ? 'CPU' : metric === 'memory' ? '内存' : 'GPU';
}

export function metricValue(snapshot: Snapshot, metric: AlertMetric): number {
  if (metric === 'cpu') return snapshot.system.cpu_percent;
  if (metric === 'memory') {
    return snapshot.system.mem_total_bytes > 0
      ? (snapshot.system.mem_used_bytes / snapshot.system.mem_total_bytes) * 100
      : 0;
  }
  return snapshot.system.gpus.reduce((max, gpu) => Math.max(max, gpu.utilization_percent), 0);
}

export function loadAlertRules(): AlertRule[] {
  try {
    const parsed = JSON.parse(localStorage.getItem(ALERT_RULES_KEY) ?? 'null') as AlertRule[] | null;
    return Array.isArray(parsed) && parsed.length > 0 ? parsed : DEFAULT_ALERT_RULES;
  } catch {
    return DEFAULT_ALERT_RULES;
  }
}

export function loadAlertEvents(): AlertEvent[] {
  try {
    const parsed = JSON.parse(localStorage.getItem(ALERT_EVENTS_KEY) ?? 'null') as AlertEvent[] | null;
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

export function saveAlertRules(rules: AlertRule[]): void {
  localStorage.setItem(ALERT_RULES_KEY, JSON.stringify(rules));
}

export function saveAlertEvents(events: AlertEvent[]): void {
  localStorage.setItem(ALERT_EVENTS_KEY, JSON.stringify(events.slice(0, 120)));
}

export function useAlertEngine(
  snapshot: Snapshot | null,
  rules: AlertRule[],
  setEvents: Dispatch<SetStateAction<AlertEvent[]>>,
  onNotify: (message: string) => void,
): void {
  const streakRef = useRef<Map<string, number>>(new Map());
  const cooldownRef = useRef<Map<string, number>>(new Map());
  const windowId = useRef(`win-${Math.random().toString(36).slice(2)}`);
  const rulesRef = useRef(rules);
  const notifyRef = useRef(onNotify);
  rulesRef.current = rules;
  notifyRef.current = onNotify;

  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key === ALERT_EVENTS_KEY) setEvents(loadAlertEvents());
      if (event.key === ALERT_RULES_KEY) streakRef.current.clear();
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, [setEvents]);

  useEffect(() => {
    if (!snapshot) return;
    const now = Date.now();
    try {
      const raw = localStorage.getItem(LEADER_KEY);
      const lease = raw ? (JSON.parse(raw) as { id: string; ts: number }) : null;
      if (lease && lease.id !== windowId.current && now - lease.ts < 3500) return;
      localStorage.setItem(LEADER_KEY, JSON.stringify({ id: windowId.current, ts: now }));
    } catch {
      // localStorage unavailable: still evaluate in this window
    }

    const generated: AlertEvent[] = [];
    for (const rule of rulesRef.current) {
      if (!rule.enabled) {
        streakRef.current.set(rule.id, 0);
        continue;
      }
      const value = metricValue(snapshot, rule.metric);
      const streak = value >= rule.threshold ? (streakRef.current.get(rule.id) ?? 0) + 1 : 0;
      streakRef.current.set(rule.id, streak);
      const lastFired = cooldownRef.current.get(rule.id) ?? 0;
      if (streak >= rule.sustainSamples && now - lastFired > 60_000) {
        cooldownRef.current.set(rule.id, now);
        streakRef.current.set(rule.id, 0);
        const message = `${rule.name}：${metricLabel(rule.metric)} ${value.toFixed(1)}% ≥ ${rule.threshold}%（持续 ${rule.sustainSamples} 次采样）`;
        generated.push({
          id: `${now}-${rule.id}`,
          ruleId: rule.id,
          ruleName: rule.name,
          metric: rule.metric,
          value,
          threshold: rule.threshold,
          triggeredAt: snapshot.taken_at_ms || now,
          message,
        });
      }
    }
    if (generated.length > 0) {
      setEvents((previous) => {
        const merged = [...generated, ...previous].slice(0, 120);
        saveAlertEvents(merged);
        return merged;
      });
      notifyRef.current(generated[0].message);
    }
  }, [snapshot, setEvents]);
}
