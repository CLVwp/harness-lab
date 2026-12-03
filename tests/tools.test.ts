import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, mkdir } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createDefaultTools, createToolRegistry } from '../src/harness/tools/index.ts';
import { globToRegExp } from '../src/harness/tools/search.ts';

async function sandbox(): Promise<string> {
  const cwd = await mkdtemp(join(tmpdir(), 'harness-tools-'));
  await mkdir(join(cwd, 'src'), { recursive: true });
  await writeFile(join(cwd, 'src', 'a.ts'), 'export const a = 1;\n// TODO: b\n', 'utf8');
  await writeFile(join(cwd, 'src', 'b.md'), '# doc\nTODO: c\n', 'utf8');
  await writeFile(join(cwd, 'src', 'bin.dat'), 'x\u0000y', 'utf8');
  return cwd;
}

const registry = createToolRegistry(createDefaultTools());
const tool = (name: string) => registry.get(name)!;

test('le registre expose des specs conformes et refuse les doublons', () => {
  const specs = registry.specs();
  assert.ok(specs.length >= 6);
  for (const spec of specs) {
    assert.ok(spec.name && spec.description);
    assert.equal((spec.parameters as { type?: string }).type, 'object');
  }
  assert.throws(() => createToolRegistry([tool('read_file'), tool('read_file')]), /duplique/);
});

test('read_file renvoie des numeros de ligne', async () => {
  const cwd = await sandbox();
  const result = await tool('read_file').run({ path: 'src/a.ts' }, { cwd, maxOutputChars: 10_000 });
  assert.match(result.content, /1\| export const a = 1;/);
  assert.match(result.content, /2\| \/\/ TODO: b/);
});

test('read_file respecte offset/limit', async () => {
  const cwd = await sandbox();
  const result = await tool('read_file').run({ path: 'src/a.ts', offset: 1, limit: 1 }, { cwd, maxOutputChars: 10_000 });
  assert.match(result.content, /2\| \/\/ TODO: b/);
  assert.doesNotMatch(result.content, /export const/);
});

test('write_file puis edit_file modifient reellement le disque', async () => {
  const cwd = await sandbox();
  await tool('write_file').run({ path: 'notes/x.txt', content: 'bonjour' }, { cwd, maxOutputChars: 10_000 });
  const edited = await tool('edit_file').run(
    { path: 'notes/x.txt', old_string: 'bonjour', new_string: 'salut' },
    { cwd, maxOutputChars: 10_000 },
  );
  assert.equal(edited.isError, undefined);
  const reread = await tool('read_file').run({ path: 'notes/x.txt' }, { cwd, maxOutputChars: 10_000 });
  assert.match(reread.content, /salut/);
});

test('edit_file echoue proprement si le texte est ambigu ou absent', async () => {
  const cwd = await sandbox();
  await tool('write_file').run({ path: 'dup.txt', content: 'x\nx\n' }, { cwd, maxOutputChars: 1000 });
  const ambiguous = await tool('edit_file').run(
    { path: 'dup.txt', old_string: 'x', new_string: 'y' },
    { cwd, maxOutputChars: 1000 },
  );
  assert.equal(ambiguous.isError, true);
  assert.match(ambiguous.content, /apparait 2 fois/);

  const all = await tool('edit_file').run(
    { path: 'dup.txt', old_string: 'x', new_string: 'y', replace_all: true },
    { cwd, maxOutputChars: 1000 },
  );
  assert.equal(all.isError, undefined);

  const missing = await tool('edit_file').run(
    { path: 'dup.txt', old_string: 'zzz', new_string: 'q' },
    { cwd, maxOutputChars: 1000 },
  );
  assert.equal(missing.isError, true);
  assert.match(missing.content, /introuvable/);
});

test('globToRegExp gere *, ** et ?', () => {
  assert.ok(globToRegExp('**/*.ts').test('src/a.ts'));
  assert.ok(globToRegExp('**/*.ts').test('a.ts'));
  assert.ok(!globToRegExp('**/*.ts').test('a.md'));
  assert.ok(globToRegExp('src/*.md').test('src/b.md'));
  assert.ok(!globToRegExp('src/*.md').test('src/deep/b.md'));
  assert.ok(globToRegExp('a?c').test('abc'));
});

test('glob liste les fichiers attendus et ignore les binaires', async () => {
  const cwd = await sandbox();
  const result = await tool('glob').run({ pattern: '**/*.ts' }, { cwd, maxOutputChars: 10_000 });
  assert.match(result.content, /src\/a\.ts/);
  assert.doesNotMatch(result.content, /b\.md/);
});

test('grep renvoie chemin:ligne: texte et respecte max_results', async () => {
  const cwd = await sandbox();
  const result = await tool('grep').run({ pattern: 'TODO' }, { cwd, maxOutputChars: 10_000 });
  assert.match(result.content, /src\/a\.ts:2: \/\/ TODO: b/);
  assert.match(result.content, /src\/b\.md:2: TODO: c/);

  const limited = await tool('grep').run({ pattern: 'TODO', max_results: 1 }, { cwd, maxOutputChars: 10_000 });
  assert.match(limited.content, /limite de 1 resultats/);
});

test('grep signale une regex invalide au lieu de crasher', async () => {
  const cwd = await sandbox();
  const result = await tool('grep').run({ pattern: '(' }, { cwd, maxOutputChars: 1000 });
  assert.equal(result.isError, true);
  assert.match(result.content, /regex invalide/);
});

test('bash renvoie le code de sortie et les sorties', async () => {
  const cwd = await sandbox();
  const ok = await tool('bash').run({ command: 'echo bonjour' }, { cwd, maxOutputChars: 10_000 });
  assert.match(ok.content, /code de sortie: 0/);
  assert.match(ok.content, /bonjour/);

  const ko = await tool('bash').run({ command: 'exit 3' }, { cwd, maxOutputChars: 10_000 });
  assert.equal(ko.isError, true);
  assert.match(ko.content, /code de sortie: 3/);
});

test('la sortie d outil est tronquee au maxOutputChars', async () => {
  const cwd = await sandbox();
  const result = await tool('read_file').run({ path: 'src/a.ts' }, { cwd, maxOutputChars: 12 });
  assert.match(result.content, /sortie tronquee/);
  assert.ok(result.content.length < 200);
});
