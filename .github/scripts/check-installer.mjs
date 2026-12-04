// Compiles the installer script with the debug programs, as a release does with its own: a mistake in installer.iss shows
// in Verify, before a release. Windows only (Inno Setup 6 is on GitHub's Windows runners). The installer goes to
// installer-check/, which nothing keeps.
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync } from 'node:fs';
import { join, resolve } from 'node:path';

const out = resolve('installer-check');
const files = join(out, 'files');
mkdirSync(files, { recursive: true });
for (const exe of ['xiox-ui.exe', 'xiox-sentinel.exe']) copyFileSync(join('target', 'debug', exe), join(files, exe));
const iscc = join(process.env['ProgramFiles(x86)'] ?? 'C:\\Program Files (x86)', 'Inno Setup 6', 'ISCC.exe');
const run = spawnSync(iscc, [
  '/Q', '/DApp=Xiox', '/DVersion=0.0.0', '/DExe=xiox-ui.exe', '/DSentinel=xiox-sentinel.exe',
  `/DSource=${files}`, `/O${out}`, join('.github', 'scripts', 'installer.iss'),
], { stdio: 'inherit' });
if (run.error) throw run.error;
process.exit(run.status ?? 1);
