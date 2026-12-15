import { useEffect, useRef } from 'react';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { wsTerminal } from '../api';
import { decodeBase64 } from '../format';
import type { TerminalInfo, TerminalWsFrame } from '../types';

const THEME = {
  background: '#080d16',
  foreground: '#d7e3f4',
  cursor: '#2dd4bf',
  cursorAccent: '#080d16',
  selectionBackground: 'rgba(45, 212, 191, 0.28)',
  black: '#1b2434',
  red: '#f87171',
  green: '#34d399',
  yellow: '#fbbf24',
  blue: '#60a5fa',
  magenta: '#c084fc',
  cyan: '#2dd4bf',
  white: '#d7e3f4',
  brightBlack: '#475569',
  brightRed: '#fca5a5',
  brightGreen: '#6ee7b7',
  brightYellow: '#fcd34d',
  brightBlue: '#93c5fd',
  brightMagenta: '#d8b4fe',
  brightCyan: '#5eead4',
  brightWhite: '#f8fafc',
};

interface TerminalPaneProps {
  session: TerminalInfo;
  active: boolean;
  /** True when this UI created the session in the current app run. */
  fresh: boolean;
  onInfo: (info: TerminalInfo) => void;
  onExit: (code: number | null) => void;
}

export function TerminalPane({ session, active, fresh, onInfo, onExit }: TerminalPaneProps) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const activeRef = useRef(active);
  const callbacksRef = useRef({ onInfo, onExit });
  const refitRef = useRef<(() => void) | null>(null);
  activeRef.current = active;
  callbacksRef.current = { onInfo, onExit };

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    // Captured once for this mount: only the first sync of a freshly created
    // session should flush held back ConPTY cursor-query replies.
    let freshOnMount = fresh;

    const term = new Terminal({
      fontFamily: '"Cascadia Mono", "JetBrains Mono", Consolas, "Courier New", monospace',
      fontSize: 13,
      lineHeight: 1.25,
      cursorBlink: true,
      scrollback: 5000,
      theme: THEME,
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host);

    let disposed = false;
    let exited = false;
    let replaying = true;
    let pendingReplies: string[] = [];
    let ws: WebSocket | null = null;
    let reconnectTimer: number | undefined;
    let resizeTimer: number | undefined;
    let connectTimer: number | undefined;

    const sendJson = (payload: unknown) => {
      if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify(payload));
      }
    };

    const sendResize = () => {
      if (disposed || !activeRef.current) return;
      if (host.clientWidth < 40 || host.clientHeight < 40) return;
      try {
        fit.fit();
      } catch {
        // host not measurable yet
      }
      sendJson({ type: 'resize', cols: term.cols, rows: term.rows });
    };

    const scheduleResize = () => {
      window.clearTimeout(resizeTimer);
      resizeTimer = window.setTimeout(sendResize, 80);
    };

    refitRef.current = () => {
      sendResize();
      term.focus();
    };

    term.onData((data) => {
      if (replaying) {
        // xterm answers ConPTY cursor queries while replaying backlog; hold
        // the replies until the server marks the replay as synced.
        if (/^\x1b\[\d+;\d+R$/.test(data)) pendingReplies.push(data);
        return;
      }
      sendJson({ type: 'input', data });
    });

    const connect = () => {
      if (disposed || exited) return;
      ws = wsTerminal(session.id);
      replaying = true;
      pendingReplies = [];
      ws.onopen = () => {
        if (activeRef.current) scheduleResize();
      };
      ws.onmessage = (event) => {
        let frame: TerminalWsFrame;
        try {
          frame = JSON.parse(String(event.data)) as TerminalWsFrame;
        } catch {
          return;
        }
        if (frame.type === 'info') {
          callbacksRef.current.onInfo(frame.info);
        } else if (frame.type === 'output') {
          term.write(decodeBase64(frame.data_base64));
        } else if (frame.type === 'synced') {
          replaying = false;
          if (pendingReplies.length > 0) {
            // Fresh sessions need their initial ConPTY cursor-query reply;
            // re-attached sessions discard stale replies so the shell is not
            // fed escape sequences during replay.
            if (freshOnMount) {
              sendJson({ type: 'input', data: pendingReplies.join('') });
              freshOnMount = false;
            }
            pendingReplies = [];
          }
          scheduleResize();
        } else if (frame.type === 'exit') {
          exited = true;
          term.write(
            `\r\n\x1b[38;5;244m[TermScope] 会话已结束${frame.exit_code !== null ? `，退出码 ${frame.exit_code}` : ''}\x1b[0m\r\n`,
          );
          callbacksRef.current.onExit(frame.exit_code);
        }
      };
      ws.onclose = () => {
        ws = null;
        if (disposed || exited) return;
        reconnectTimer = window.setTimeout(connect, 1500);
      };
      ws.onerror = () => {
        // onclose drives the retry
      };
    };

    connect();

    const observer = new ResizeObserver(() => {
      if (activeRef.current) scheduleResize();
    });
    observer.observe(host);

    if (activeRef.current) {
      connectTimer = window.setTimeout(() => {
        sendResize();
        term.focus();
      }, 40);
    }

    return () => {
      disposed = true;
      refitRef.current = null;
      observer.disconnect();
      window.clearTimeout(reconnectTimer);
      window.clearTimeout(resizeTimer);
      window.clearTimeout(connectTimer);
      ws?.close();
      ws = null;
      term.dispose();
    };
  }, [session.id]);

  useEffect(() => {
    activeRef.current = active;
    if (!active) return;
    const timer = window.setTimeout(() => {
      refitRef.current?.();
    }, 50);
    return () => window.clearTimeout(timer);
  }, [active]);

  return <div ref={hostRef} className="terminal-host" />;
}
