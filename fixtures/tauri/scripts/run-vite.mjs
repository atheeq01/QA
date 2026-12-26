import { existsSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const __dirname = dirname(fileURLToPath(import.meta.url));
const tauriRoot = resolve(__dirname, '..');
const webModules = resolve(tauriRoot, '..', 'web', 'node_modules');
const viteBin = resolve(webModules, 'vite', 'bin', 'vite.js');

if (!existsSync(viteBin)) {
  console.error(`Missing cached vite at ${viteBin}`);
  process.exit(1);
}

const mode = process.argv[2] || 'build';
const args =
  mode === 'dev'
    ? [viteBin, '--config', resolve(tauriRoot, 'vite.config.mjs'), '--host', '127.0.0.1', '--port', '4174', '--strictPort']
    : [viteBin, 'build', '--config', resolve(tauriRoot, 'vite.config.mjs')];

const res = spawnSync(process.execPath, args, {
  cwd: tauriRoot,
  stdio: 'inherit',
  env: {
    ...process.env,
    NODE_PATH: webModules,
  },
});

process.exit(res.status ?? 1);
