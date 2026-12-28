import { useEffect, useRef } from 'react';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { wsTerminal } from '../api';
import { decodeBase64 } from '../format';
import type { TerminalInfo, TerminalWsFrame } from '../types';

const EMBER_THEME = {
  background: '#1b1512',
  foreground: '#f0e4d4',
  cursor: '#f29f58',
  cursorAccent: '#1b1512',
  selectionBackground: 'rgba(242, 159, 88, 0.28)',
  black: '#2b231d',
  red: '#ef7b62',
  green: '#8bc7a7',
  yellow: '#e9c46a',
  blue: '#9bbcd0',
  magenta: '#d59ab3',
  cyan: '#78c2b0',
  white: '#f0e4d4',
  brightBlack: '#756558',
  brightRed: '#ff9c86',
  brightGreen: '#a7dec0',
  brightYellow: '#f4d88b',
  brightBlue: '#b7d2e3',
  brightMagenta: '#e7b6cb',
  brightCyan: '#9ad8ca',
  brightWhite: '#fff8ee',
};

const PAPER_THEME = {
  ...EMBER_THEME,
  background: '#fbf5ea',
  foreground: '#2d241c',
  cursor: '#c95c2e',
  cursorAccent: '#fbf5ea',
  selectionBackground: 'rgba(201, 92, 46, 0.18)',
  black: '#4a3b30',
  white: '#3b2f26',
  brightBlack: '#8c7a6a',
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

    const initialTheme = document.documentElement.dataset.theme === 'paper' ? PAPER_THEME : EMBER_THEME;
    const term = new Terminal({
      fontFamily: '"Cascadia Mono", "JetBrains Mono", Consolas, "Courier New", monospace',
      fontSize: Number(localStorage.getItem('termscope_term_font') ?? 13) || 13,
      lineHeight: 1.25,
      cursorBlink: true,
      scrollback: 5000,
      theme: initialTheme,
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
      if (disposed) return;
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
      if (activeRef.current) term.focus();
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
      scheduleResize();
    });
    observer.observe(host);
    const themeObserver = new MutationObserver(() => {
      term.options.theme = document.documentElement.dataset.theme === 'paper' ? PAPER_THEME : EMBER_THEME;
    });
    themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
    const onFontChange = (event: Event) => {
      const size = Number((event as CustomEvent<number>).detail);
      if (size >= 10 && size <= 24) {
        term.options.fontSize = size;
        sendResize();
      }
    };
    window.addEventListener('termscope:font', onFontChange);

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
      themeObserver.disconnect();
      window.removeEventListener('termscope:font', onFontChange);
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
