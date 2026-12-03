import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
  detectPlatform,
  fingerprint,
  loadPlatform,
  parseProbe,
  platformCachePath,
  platformSection,
  probeAvailable,
  shellFamilyOf,
} from '../src/harness/platform.ts';
import { buildSystemPrompt } from '../src/harness/prompt.ts';
import { createDefaultTools } from '../src/harness/tools/index.ts';

const sandbox = () => mkdtemp(join(tmpdir(), 'harness-platform-'));
const CMD = 'C:\\WINDOWS\\system32\\cmd.exe';

test('le shell utilise est celui que tools/bash.ts utilisera vraiment', () => {
  assert.equal(fingerprint('C:\\projet', { ComSpec: CMD }, 'win32').family, 'cmd');
  // HARNESS_SHELL gagne : c'est lui que `exec` recoit.
  const bash = detectPlatform('C:\\projet', { ComSpec: CMD, HARNESS_SHELL: '/usr/bin/bash' }, 'win32', () => []);
  assert.equal(bash.family, 'posix');
  assert.equal(bash.shell, '/usr/bin/bash');
  assert.equal(detectPlatform('/home/x', {}, 'linux', () => []).family, 'posix');
  assert.equal(shellFamilyOf('C:\\Program Files\\PowerShell\\7\\pwsh.exe'), 'powershell');
});

test('la sonde lit des chemins Windows qui contiennent des espaces', () => {
  // Le piege : decouper sur les espaces casse « C:\Program Files\... ».
  const out = [
    'C:\\Program Files\\Git\\usr\\bin\\ls.exe',
    'C:\\Program Files\\Git\\usr\\bin\\cat.exe',
    'C:\\Windows\\System32\\find.exe',
    'C:\\Program Files\\Git\\usr\\bin\\wc.exe',
    '',
  ].join('\r\n');
  assert.deepEqual(parseProbe(out, 'cmd'), ['ls', 'cat', 'find', 'wc']);
  assert.deepEqual(parseProbe('ls cat grep node', 'posix'), ['ls', 'cat', 'grep', 'node']);
});

test('le bloc dit ce qui existe, ce qui manque, et se tait quand il ne sait pas', () => {
  const found = platformSection({ ...fingerprint('/tmp/x', {}, 'linux'), available: ['ls', 'cat', 'git'] });
  assert.match(found, /Trouvees dans le PATH: ls cat git/);
  assert.match(found, /Absentes: .*grep/);
  assert.match(found, /Shell des outils: \/bin\/sh/);

  const windows = platformSection({ ...fingerprint('C:\\p', { ComSpec: CMD }, 'win32'), available: ['ls', 'find'] });
  assert.match(windows, /Builtins cmd\.exe/);

  // Sonde impossible : aucune affirmation, juste la regle.
  const unknown = platformSection({ ...fingerprint('/tmp/x', {}, 'linux'), available: undefined });
  assert.ok(!/Trouvees dans le PATH/.test(unknown), 'pas de faux negatif quand la sonde echoue');
  assert.match(unknown, /ne rejoue pas la meme/);
});

test('le cache evite de relancer la sonde, et se perime si le shell change', async () => {
  const cwd = await sandbox();
  const calls: string[] = [];
  const probe = (fp: { shell: string }) => {
    calls.push(fp.shell);
    return ['ls', 'cat'];
  };

  const first = loadPlatform(cwd, { ComSpec: CMD }, 'win32', probe);
  assert.equal(calls.length, 1);
  const cached = JSON.parse(await readFile(platformCachePath(cwd), 'utf8'));
  assert.deepEqual(cached.available, ['ls', 'cat']);

  const second = loadPlatform(cwd, { ComSpec: CMD }, 'win32', probe);
  assert.equal(calls.length, 1, 'deuxieme appel : cache, pas de sonde');
  assert.equal(second.detectedAt, first.detectedAt);

  // HARNESS_SHELL pose plus tard : le cache doit etre refait.
  const switched = loadPlatform(cwd, { ComSpec: CMD, HARNESS_SHELL: '/usr/bin/bash' }, 'win32', probe);
  assert.equal(calls.length, 2);
  assert.equal(switched.family, 'posix');
});

test('la sonde reelle ne casse rien sur cette machine', () => {
  const fp = fingerprint(process.cwd());
  const available = probeAvailable(fp);
  assert.ok(available === undefined || Array.isArray(available));
  if (Array.isArray(available)) assert.ok(available.every((c) => typeof c === 'string'));
});

test('le prompt systeme contient la section environnement avant les outils', async () => {
  const cwd = await sandbox();
  const prompt = buildSystemPrompt({
    cwd,
    tools: createDefaultTools(),
    model: 'mock-1',
    provider: 'mock',
  });
  assert.match(prompt, /## Environnement/);
  assert.match(prompt, /Shell des outils:/);
  assert.ok(prompt.includes(cwd), 'le repertoire de travail reste annonce');
  assert.ok(prompt.indexOf('## Environnement') < prompt.indexOf('## Outils'));
});
