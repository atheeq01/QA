import { existsSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const __dirname = dirname(fileURLToPath(import.meta.url));
const studioRoot = resolve(__dirname, '..');
const localModules = resolve(studioRoot, 'node_modules');
const fallbackModules = resolve(studioRoot, '..', 'fixtures', 'web', 'node_modules');

function findTool(rel) {
  const local = resolve(localModules, rel);
  if (existsSync(local)) return local;
  return resolve(fallbackModules, rel);
}

const viteBin = findTool('vite/bin/vite.js');
const tscBin = findTool('typescript/bin/tsc');
const mode = process.argv[2] || 'build';

if (mode === 'typecheck') {
  if (!existsSync(tscBin)) {
    console.error(`Missing tsc at ${tscBin}`);
    process.exit(1);
  }
  const res = spawnSync(process.execPath, [tscBin, '-p', resolve(studioRoot, 'tsconfig.json')], {
    cwd: studioRoot,
    stdio: 'inherit',
  });
  process.exit(res.status ?? 1);
}

if (!existsSync(viteBin)) {
  console.error(`Missing vite at ${viteBin}`);
  process.exit(1);
}

const args =
  mode === 'dev'
    ? [
        viteBin,
        '--configLoader',
        'native',
        '--config',
        resolve(studioRoot, 'vite.config.mjs'),
        '--host',
        '127.0.0.1',
        '--port',
        '4175',
        '--strictPort',
      ]
    : [viteBin, 'build', '--configLoader', 'native', '--config', resolve(studioRoot, 'vite.config.mjs')];

const res = spawnSync(process.execPath, args, {
  cwd: studioRoot,
  stdio: 'inherit',
});

process.exit(res.status ?? 1);
