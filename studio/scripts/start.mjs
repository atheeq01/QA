import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';

const args = process.argv.slice(2);
const platform = { darwin: 'macos', win32: 'windows', linux: 'linux' }[process.platform];

function fail(message) {
  console.error(message);
  if (platform) console.error('See setup/' + platform + '/README.md from the repository root.');
  process.exit(1);
}

function run(command, ...argv) {
  const result = spawnSync(command, argv, { stdio: 'inherit' });
  if (result.error) fail(result.error.message);
  if (result.status !== 0) fail(command + ' failed.');
}

if (!platform || !process.env.npm_execpath) fail('Use npm --prefix studio start on Windows, macOS or Linux.');
if (args.length > 1 || (args.length && !['--check', '--build-only'].includes(args[0]))) {
  fail('Use no argument, --check or --build-only.');
}
const [major, minor] = process.versions.node.split('.').map(Number);
if (major < 22 || (major === 22 && minor < 6)) fail('Install Node.js 22.6 or newer.');
for (const tool of ['git', 'rustc', 'cargo']) run(tool, '--version');
if (platform === 'linux') {
  run('pkg-config', '--modversion', 'webkit2gtk-4.1');
  for (const tool of ['/usr/bin/zenity', '/usr/bin/xdg-open']) {
    if (!existsSync(tool)) fail('Missing ' + tool);
  }
}
if (platform === 'macos') run('xcode-select', '-p');
if (args[0] === '--check') process.exit(0);

const stamp = 'node_modules/.qa-forge-install';
const digest = createHash('sha256').update([platform, process.arch, process.versions.node].join('/'))
  .update(readFileSync('package.json')).update(readFileSync('package-lock.json')).digest('hex');
function dependenciesReady() {
  if (!existsSync(stamp) || readFileSync(stamp, 'utf8') !== digest) return false;
  if (!existsSync('node_modules/vite/bin/vite.js')) return false;
  return spawnSync(process.execPath, [
    process.env.npm_execpath, 'ls', '--depth=0', '--include=dev', '--json',
  ], { stdio: 'ignore' }).status === 0;
}
if (!dependenciesReady()) {
  console.log('Installing Studio dependencies from package-lock.json...');
  run(process.execPath, process.env.npm_execpath, 'ci', '--include=dev', '--include=optional');
  writeFileSync(stamp, digest);
}
run(process.execPath, 'scripts/run-vite.mjs', 'build');
run('cargo', 'build', '--locked', '--manifest-path', '../Cargo.toml');
run('cargo', args[0] === '--build-only' ? 'build' : 'run', '--locked',
  '--manifest-path', 'src-tauri/Cargo.toml', '--features', 'tauri/custom-protocol');
