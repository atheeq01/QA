import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const configUrl = new URL('../src-tauri/installer.windows.json', import.meta.url);
const config = JSON.parse(readFileSync(configUrl, 'utf8'));
if (process.platform !== 'win32' || process.arch !== 'x64') {
  throw new Error('The Windows installer requires an x64 Windows build host.');
}

function run(command, args) {
  const child = spawnSync(command, args, { cwd: root, stdio: 'inherit' });
  if (child.error) throw child.error;
  if (child.status !== 0) process.exit(child.status ?? 1);
}

run('cargo', ['build', '--release', '--locked', '--bin', 'ui_automation']);
for (const worker of ['Windows', 'Target']) {
  const folder = worker.toLowerCase() + '-mcp';
  const destinations = Object.entries(config.bundle.resources)
    .filter(([, destination]) => destination === `workers/${folder}/`);
  if (destinations.length !== 1) {
    throw new Error(`Expected one installer resource mapping for ${folder}.`);
  }
  const [[source]] = destinations;
  const output = fileURLToPath(new URL(source, configUrl));
  run('dotnet', ['publish', 'workers/' + folder + '/QaForge.' + worker + 'Mcp',
    '-c', 'Release', '-r', 'win-x64', '--self-contained', 'true', '-o', output,
    '-p:DebugType=None', '-p:DebugSymbols=false']);
}
