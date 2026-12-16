import { Fragment, useEffect, useMemo, useState } from 'react';
import type { ProcessInfo, Snapshot } from '../types';
import type { ConfirmRequest } from '../components/Modal';
import type { ToastKind } from '../components/Toasts';
import { apiKillProcess, apiTrimProcess } from '../api';
import {
  formatBytes,
  formatClock,
  formatDateTime,
  formatDuration,
  formatMiB,
  formatPercent,
} from '../format';
import { IconSearch } from '../components/Icons';

type SortKey = 'cpu' | 'mem' | 'gpu' | 'pid' | 'name';

interface ProcessesProps {
  snapshot: Snapshot | null;
  jump: { filter: string; nonce: number } | null;
  pushToast: (message: string, kind?: ToastKind) => void;
  confirm: (request: ConfirmRequest) => void;
}

const SORT_OPTIONS: { key: SortKey; label: string }[] = [
  { key: 'cpu', label: 'CPU' },
  { key: 'mem', label: '内存' },
  { key: 'gpu', label: 'GPU' },
  { key: 'pid', label: 'PID' },
  { key: 'name', label: '名称' },
];

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export function Processes({ snapshot, jump, pushToast, confirm }: ProcessesProps) {
  const [filter, setFilter] = useState('');
  const [sort, setSort] = useState<SortKey>('cpu');
  const [expanded, setExpanded] = useState<number | null>(null);

  useEffect(() => {
    if (jump) setFilter(jump.filter);
  }, [jump]);

  const processes = snapshot?.processes ?? [];

  const list = useMemo(() => {
    const needle = filter.trim().toLowerCase();
    const filtered = needle
      ? processes.filter(
          (process) =>
            process.name.toLowerCase().includes(needle) ||
            String(process.pid) === needle ||
            (process.exe ?? '').toLowerCase().includes(needle),
        )
      : processes;
    const sorted = [...filtered];
    sorted.sort((a, b) => {
      switch (sort) {
        case 'cpu':
          return b.cpu_percent - a.cpu_percent || a.pid - b.pid;
        case 'mem':
          return b.memory_bytes - a.memory_bytes || a.pid - b.pid;
        case 'gpu':
          return (
            b.gpu_percent - a.gpu_percent ||
            b.gpu_dedicated_bytes - a.gpu_dedicated_bytes ||
            a.pid - b.pid
          );
        case 'pid':
          return a.pid - b.pid;
        case 'name':
          return a.name.toLowerCase().localeCompare(b.name.toLowerCase()) || a.pid - b.pid;
      }
    });
    return sorted;
  }, [processes, filter, sort]);

  const maxCpu = useMemo(() => list.reduce((max, process) => Math.max(max, process.cpu_percent), 0.1), [list]);
  const maxMem = useMemo(() => list.reduce((max, process) => Math.max(max, process.memory_bytes), 1), [list]);
  const maxGpu = useMemo(
    () => list.reduce((max, process) => Math.max(max, process.gpu_percent), 0.1),
    [list],
  );

  const requestKill = (process: ProcessInfo, tree: boolean) => {
    confirm({
      title: tree ? `结束进程树 #${process.pid}？` : `结束进程 #${process.pid}？`,
      message: (
        <>
          将终止 <strong>{process.name}</strong>
          {tree ? ' 及其全部子进程（由深到浅，最后结束父进程）' : ''}，未保存的数据可能丢失。
        </>
      ),
      detail: process.exe ?? process.cmd ?? undefined,
      confirmLabel: tree ? '结束进程树' : '结束进程',
      danger: true,
      onConfirm: async () => {
        try {
          const response = await apiKillProcess(process.pid, tree);
          if (response.killed.length > 0) {
            pushToast(
              `已结束 ${response.killed.length} 个进程：${response.killed.map((pid) => `#${pid}`).join('、')}`,
              'success',
            );
          }
          if (response.failed.length > 0) {
            pushToast(`部分失败：${response.failed[0].error}`, 'error');
          }
          if (response.skipped.length > 0) {
            pushToast(`已跳过受保护进程：${response.skipped[0].name}（${response.skipped[0].reason}）`, 'warning');
          }
          if (response.killed.length === 0 && response.failed.length === 0 && response.skipped.length === 0) {
            pushToast('未结束任何进程（目标可能已退出）', 'warning');
          }
        } catch (err) {
          pushToast(errorText(err), 'error');
        }
      },
    });
  };

  const requestTrim = (process: ProcessInfo) => {
    confirm({
      title: `裁剪进程 #${process.pid} 的工作集？`,
      message: (
        <>
          将请求 Windows 把 <strong>{process.name}</strong> 的工作集内存换出到页面文件。当前占用{' '}
          <span className="mono">{formatMiB(process.memory_bytes)} MiB</span>；进程随后会按需重新载入。
        </>
      ),
      confirmLabel: '裁剪内存',
      onConfirm: async () => {
        try {
          const result = await apiTrimProcess(process.pid);
          pushToast(
            `已裁剪 ${result.name}：${formatBytes(result.before_bytes)} → ${formatBytes(result.after_bytes)}（释放 ${formatBytes(result.freed_bytes)}）`,
            'success',
          );
        } catch (err) {
          pushToast(errorText(err), 'error');
        }
      },
    });
  };

  return (
    <div className="view">
      <header className="view-header">
        <div>
          <h1>进程</h1>
          <p>
            {snapshot
              ? `共 ${snapshot.system.process_count} 个进程 · 采样 #${snapshot.seq} · ${formatClock(snapshot.taken_at_ms)}`
              : '等待首个采样点…'}
          </p>
        </div>
        <div className="toolbar">
          <div className="search-box">
            <IconSearch size={15} />
            <input
              value={filter}
              onChange={(event) => setFilter(event.target.value)}
              placeholder="搜索进程名、PID 或路径…"
              spellCheck={false}
            />
          </div>
          <div className="segmented" role="group" aria-label="排序方式">
            {SORT_OPTIONS.map((option) => (
              <button
                key={option.key}
                className={sort === option.key ? 'active' : ''}
                onClick={() => setSort(option.key)}
              >
                {option.label}
              </button>
            ))}
          </div>
        </div>
      </header>

      <div className="proc-summary muted">
        显示 {list.length} / {processes.length} 个进程 · 点击任意行展开命令行、用户、线程/句柄与 I/O 详情 · 受保护的系统关键进程会被后端拒绝结束并说明原因
      </div>

      <div className="panel proc-panel">
        <div className="proc-grid proc-head">
          <span>PID</span>
          <span>名称 / 路径</span>
          <span>CPU</span>
          <span>内存</span>
          <span>GPU</span>
          <span>状态</span>
          <span>运行时长</span>
          <span className="actions-head">操作</span>
        </div>
        <div className="proc-body">
          {list.map((process) => {
            const isOpen = expanded === process.pid;
            return (
              <Fragment key={process.pid}>
                <div
                  className={`proc-row proc-grid ${isOpen ? 'expanded' : ''}`}
                  onClick={() => setExpanded(isOpen ? null : process.pid)}
                >
                  <span className="mono pid-cell">#{process.pid}</span>
                  <span className="name-cell">
                    <span className="proc-name ellipsis" title={process.exe ?? process.name}>
                      {process.name}
                    </span>
                    <span className="proc-sub ellipsis">
                      {process.exe ?? (process.parent_pid !== null ? `父进程 #${process.parent_pid}` : '系统进程')}
                    </span>
                  </span>
                  <span className="metric-cell">
                    <span className="metric-value mono">{formatPercent(process.cpu_percent)}</span>
                    <span className="metric-bar">
                      <span
                        className="cpu"
                        style={{ width: `${Math.min(100, (process.cpu_percent / maxCpu) * 100)}%` }}
                      />
                    </span>
                  </span>
                  <span className="metric-cell">
                    <span className="metric-value mono">{formatMiB(process.memory_bytes)} MiB</span>
                    <span className="metric-bar">
                      <span
                        className="mem"
                        style={{ width: `${Math.min(100, (process.memory_bytes / maxMem) * 100)}%` }}
                      />
                    </span>
                  </span>
                  <span className="metric-cell">
                    <span className="metric-value mono">
                      {process.gpu_percent > 0 ? formatPercent(process.gpu_percent) : '—'}
                    </span>
                    <span className="metric-bar">
                      <span
                        className="gpu"
                        style={{ width: `${Math.min(100, (process.gpu_percent / maxGpu) * 100)}%` }}
                      />
                    </span>
                  </span>
                  <span>
                    <span className={`status-pill ${process.status === 'Runnable' || process.status === 'Run' ? 'ok' : 'muted'}`}>
                      {process.status}
                    </span>
                  </span>
                  <span className="mono muted run-time">{formatDuration(process.run_time_secs)}</span>
                  <span className="actions-cell" onClick={(event) => event.stopPropagation()}>
                    <button className="btn xs danger-ghost" onClick={() => requestKill(process, false)} title="结束此进程">
                      结束
                    </button>
                    <button className="btn xs ghost" onClick={() => requestKill(process, true)} title="结束此进程及其所有子进程">
                      进程树
                    </button>
                    <button className="btn xs ghost" onClick={() => requestTrim(process)} title="裁剪工作集以释放内存">
                      内存
                    </button>
                  </span>
                </div>
                {isOpen && (
                  <div className="proc-detail">
                    <div className="detail-grid">
                      <div className="detail-span">
                        <span className="detail-label">命令行</span>
                        <span className="mono detail-value wrap">{process.cmd ?? '—'}</span>
                      </div>
                      <div className="detail-span">
                        <span className="detail-label">可执行文件</span>
                        <span className="mono detail-value wrap">{process.exe ?? '—'}</span>
                      </div>
                      <div>
                        <span className="detail-label">虚拟内存</span>
                        <span className="mono detail-value">{formatBytes(process.virtual_memory_bytes)}</span>
                      </div>
                      <div>
                        <span className="detail-label">启动时间</span>
                        <span className="mono detail-value">{formatDateTime(process.start_time_secs)}</span>
                      </div>
                      <div>
                        <span className="detail-label">磁盘读取（累计）</span>
                        <span className="mono detail-value">{formatBytes(process.disk.total_read_bytes)}</span>
                      </div>
                      <div>
                        <span className="detail-label">磁盘写入（累计）</span>
                        <span className="mono detail-value">{formatBytes(process.disk.total_written_bytes)}</span>
                      </div>
                      <div>
                        <span className="detail-label">父进程</span>
                        <span className="mono detail-value">
                          {process.parent_pid !== null ? `#${process.parent_pid}` : '—'}
                        </span>
                      </div>
                      <div>
                        <span className="detail-label">最近采样 I/O</span>
                        <span className="mono detail-value">
                          读 {formatBytes(process.disk.read_bytes)} / 写 {formatBytes(process.disk.written_bytes)}
                        </span>
                      </div>
                      <div>
                        <span className="detail-label">所属用户</span>
                        <span className="detail-value">{process.user ?? '—'}</span>
                      </div>
                      <div>
                        <span className="detail-label">线程 / 句柄</span>
                        <span className="mono detail-value">
                          {process.thread_count ?? '—'} 线程 / {process.handle_count ?? '—'} 句柄
                        </span>
                      </div>
                      <div>
                        <span className="detail-label">优先级</span>
                        <span className="detail-value">{process.priority ?? '—'}</span>
                      </div>
                      <div>
                        <span className="detail-label">GPU 使用率</span>
                        <span className="mono detail-value">
                          {process.gpu_percent > 0 ? formatPercent(process.gpu_percent) : '—'}
                        </span>
                      </div>
                      <div>
                        <span className="detail-label">GPU 专用显存</span>
                        <span className="mono detail-value">
                          {process.gpu_dedicated_bytes > 0 ? formatBytes(process.gpu_dedicated_bytes) : '—'}
                        </span>
                      </div>
                      <div>
                        <span className="detail-label">GPU 共享显存</span>
                        <span className="mono detail-value">
                          {process.gpu_shared_bytes > 0 ? formatBytes(process.gpu_shared_bytes) : '—'}
                        </span>
                      </div>
                    </div>
                  </div>
                )}
              </Fragment>
            );
          })}
          {list.length === 0 && (
            <div className="empty-row">没有匹配的进程{filter ? `（筛选：${filter}）` : ''}</div>
          )}
        </div>
      </div>
    </div>
  );
}
