import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = dirname(fileURLToPath(import.meta.url));
const webModules = resolve(__dirname, '..', 'web', 'node_modules');

function qaHealthPlugin() {
  const runNonce =
    typeof process.env.QA_FORGE_RUN_NONCE === 'string' &&
    process.env.QA_FORGE_RUN_NONCE.length > 0 &&
    process.env.QA_FORGE_RUN_NONCE.length <= 128
      ? process.env.QA_FORGE_RUN_NONCE
      : null;

  return {
    name: 'qa-forge-tauri-vite-health',
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const rawUrl = req.url || '/';
        const parsed = new URL(rawUrl, 'http://127.0.0.1:4174');
        if (req.method === 'GET' && parsed.pathname === '/__qa/health') {
          const body = JSON.stringify({
            status: 'ok',
            component: 'tauri-vite-dev',
            run_nonce: runNonce,
          });
          res.statusCode = 200;
          res.setHeader('Content-Type', 'application/json');
          res.setHeader('Cache-Control', 'no-store');
          res.end(body);
          return;
        }
        next();
      });
    },
  };
}

export default {
  root: __dirname,
  plugins: [qaHealthPlugin()],
  resolve: {
    alias: {
      react: resolve(webModules, 'react'),
      'react-dom': resolve(webModules, 'react-dom'),
      'react/jsx-runtime': resolve(webModules, 'react', 'jsx-runtime.js'),
      'react/jsx-dev-runtime': resolve(webModules, 'react', 'jsx-dev-runtime.js'),
      'react-dom/client': resolve(webModules, 'react-dom', 'client.js'),
    },
  },
  server: {
    host: '127.0.0.1',
    port: 4174,
    strictPort: true,
  },
  build: {
    outDir: resolve(__dirname, 'dist'),
    emptyOutDir: true,
  },
};
