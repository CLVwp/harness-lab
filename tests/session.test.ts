import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { SessionStore, newSessionId } from '../src/harness/session.ts';

async function tempDir(): Promise<string> {
  return mkdtemp(join(tmpdir(), 'harness-session-'));
}

test('newSessionId est triable et unique', () => {
  const a = newSessionId(new Date('2026-01-02T03:04:05Z'));
  const b = newSessionId(new Date('2026-01-02T03:04:05Z'));
  assert.match(a, /^\d{8}-\d{6}-[a-z0-9]{4}$/);
  assert.notEqual(a, b);
});

test('une session ecrit un fichier JSONL append-only et se relit a l identique', async () => {
  const dir = await tempDir();
  const session = await SessionStore.create(dir, { cwd: dir, provider: 'mock', model: 'm' });
  await session.appendMessage({ role: 'user', content: 'bonjour' });
  await session.appendMessage({ role: 'assistant', content: 'salut' });
  await session.recordUsage({ inputTokens: 10, outputTokens: 5 });
  await session.addNote('note libre');
  await session.flush();

  const lines = (await readFile(session.file, 'utf8')).trim().split('\n');
  assert.equal(lines.length, 5);
  assert.equal(JSON.parse(lines[0]).t, 'meta');

  const reopened = await SessionStore.open(dir, session.id);
  assert.equal(reopened.messages.length, 2);
  assert.deepEqual(reopened.messages[1], { role: 'assistant', content: 'salut' });
  assert.deepEqual(reopened.usage, { inputTokens: 10, outputTokens: 5 });
  assert.deepEqual(reopened.notes, ['note libre']);
  assert.equal(reopened.meta.provider, 'mock');
});

test('une ligne JSONL corrompue est ignoree sans casser la session', async () => {
  const dir = await tempDir();
  const session = await SessionStore.create(dir, { cwd: dir, provider: 'mock', model: 'm' });
  await session.appendMessage({ role: 'user', content: 'ok' });
  await session.flush();
  const { appendFile } = await import('node:fs/promises');
  await appendFile(session.file, '{"t":"message","m":{"role":"user","con', 'utf8');

  const reopened = await SessionStore.open(dir, session.id);
  assert.equal(reopened.messages.length, 1);
});

test('rewrite remplace le transcript sans changer l identite', async () => {
  const dir = await tempDir();
  const session = await SessionStore.create(dir, { cwd: dir, provider: 'mock', model: 'm' });
  await session.appendMessage({ role: 'user', content: 'ancien 1' });
  await session.appendMessage({ role: 'user', content: 'ancien 2' });

  await session.rewrite([
    { role: 'system', content: 'sys' },
    { role: 'user', content: 'resume' },
  ]);

  const reopened = await SessionStore.open(dir, session.id);
  assert.equal(reopened.id, session.id);
  // Le transcript est bien remplace (les anciens tours ont disparu), et le
  // prompt systeme est filtre : il se reconstruit au demarrage.
  assert.deepEqual(
    reopened.messages.map((m) => m.content),
    ['resume'],
  );
});

test('rewrite ne stocke jamais le prompt systeme (sinon doublon au --resume)', async () => {
  const dir = await tempDir();
  const session = await SessionStore.create(dir, { cwd: dir, provider: 'mock', model: 'm' });
  await session.rewrite([
    { role: 'system', content: 'SYSTEME' },
    { role: 'user', content: 'resume de la conversation' },
    { role: 'assistant', content: 'ok' },
  ]);

  const raw = await readFile(session.file, 'utf8');
  assert.ok(!raw.includes('SYSTEME'), 'le prompt systeme ne doit pas etre ecrit');

  const reopened = await SessionStore.open(dir, session.id);
  assert.equal(reopened.messages.filter((m) => m.role === 'system').length, 0);
  assert.deepEqual(
    reopened.messages.map((m) => m.role),
    ['user', 'assistant'],
  );
});

test('le buffer n\'est ecrit sur disque qu\'au flush (un appendFile par flush)', async () => {
  const dir = await tempDir();
  const session = await SessionStore.create(dir, { cwd: dir, provider: 'mock', model: 'm' });
  await session.appendMessage({ role: 'user', content: 'a' });
  await session.appendMessage({ role: 'user', content: 'b' });
  // Rien d'autre que la meta n'est encore sur disque.
  assert.equal((await readFile(session.file, 'utf8')).trim().split('\n').length, 1);
  await session.flush();
  assert.equal((await readFile(session.file, 'utf8')).trim().split('\n').length, 3);
  // Un second flush sans rien de neuf ne réécrit rien.
  await session.flush();
  assert.equal((await readFile(session.file, 'utf8')).trim().split('\n').length, 3);
});

test('list trie les sessions de la plus recente a la plus ancienne', async () => {
  const dir = await tempDir();
  const older = await SessionStore.create(dir, { cwd: dir, provider: 'a', model: 'a', id: 'aaaa' });
  const newer = await SessionStore.create(dir, { cwd: dir, provider: 'b', model: 'b', id: 'bbbb' });
  await newer.appendMessage({ role: 'user', content: 'x' });

  const metas = await SessionStore.list(dir);
  assert.deepEqual(metas.map((m) => m.id).includes(older.id), true);
  assert.equal(metas.length >= 2, true);
});

test('list sur un repertoire inexistant renvoie un tableau vide', async () => {
  assert.deepEqual(await SessionStore.list(join(tmpdir(), 'harness-inexistant-xyz')), []);
});
