const { spawnSync } = require('node:child_process');
const path = require('node:path');

if (process.platform !== 'win32') {
  process.exit(0);
}

const repoRoot = path.resolve(__dirname, '..');
const targetExes = ['ai-ide-tools.exe', 'ai_ide_tools.exe', 'cockpit-tools.exe', 'cockpit_tools.exe'].map((name) =>
  path.join(repoRoot, 'target', 'debug', name).replace(/'/g, "''").toLowerCase(),
);

const script = `
$ErrorActionPreference = 'Stop'
$targets = @('${targetExes.join("', '")}')
$processes = Get-CimInstance Win32_Process -Filter "Name = 'ai-ide-tools.exe' OR Name = 'ai_ide_tools.exe' OR Name = 'cockpit-tools.exe' OR Name = 'cockpit_tools.exe'" |
  Where-Object { $_.ExecutablePath -and ($targets -contains $_.ExecutablePath.ToLowerInvariant()) }
foreach ($process in $processes) {
  Stop-Process -Id $process.ProcessId -Force
  Write-Output ("Stopped stale AI IDE Tools debug process PID " + $process.ProcessId)
}
`;

const result = spawnSync(
  'powershell.exe',
  ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-Command', script],
  {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  }
);

if (result.stdout) {
  process.stdout.write(result.stdout);
}

if (result.status !== 0) {
  if (result.stderr) {
    process.stderr.write(result.stderr);
  }
  process.exit(result.status ?? 1);
}
