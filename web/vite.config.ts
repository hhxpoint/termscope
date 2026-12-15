import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// Dev-only helper: serves the bearer token configured via TERMSCOPE_TOKEN so
// the UI can run in a normal browser against `termscope serve` on :47921.
function devConfigPlugin() {
  return {
    name: 'termscope-dev-config',
    configureServer(server: { middlewares: { use: (path: string, handler: (req: unknown, res: { setHeader: (k: string, v: string) => void; end: (body: string) => void }) => void) => void } }) {
      server.middlewares.use('/__dev_config', (_req, res) => {
        res.setHeader('content-type', 'application/json');
        res.end(JSON.stringify({ token: process.env.TERMSCOPE_TOKEN ?? '', api_base: '' }));
      });
    },
  };
}

export default defineConfig({
  plugins: [react(), devConfigPlugin()],
  base: './',
  server: {
    port: 5173,
    strictPort: true,
    proxy: {
      '/api': {
        target: process.env.TERMSCOPE_API ?? 'http://127.0.0.1:47921',
        changeOrigin: true,
        ws: true,
      },
    },
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: 'chrome105',
  },
});
