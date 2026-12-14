import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, readdir, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { IoGuard } from '../src/harness/io.ts';
import { createAgent } from '../src/harness/agent.ts';
import { createPolicy } from '../src/harness/permissions.ts';
import { SessionStore } from '../src/harness/session.ts';
import { createMockProvider } from '../src/core/providers/mock.ts';
import { createDefaultTools, createToolRegistry } from '../src/harness/tools/index.ts';

async function sandbox(): Promise<string> {
  return mkdtemp(join(tmpdir(), 'harness-io-'));
}

const registry = createToolRegistry(createDefaultTools());
const tool = (name: string) => registry.get(name)!;

test('recordWrite compte octets et writes, startTurn/endTurn bornent le tour', () => {
  const io = new IoGuard({ warnMb: 1, maxWriteMbPerTurn: 1, hotWrites: 3, hotWindowMs: 1000 });
  io.startTurn();
  io.recordWrite('/a', 100, 0);
  io.recordWrite('/a', 200, 100);
  io.recordWrite('/b', 50, 200);
  const turn = io.endTurn();
  assert.equal(turn.writes, 3);
  assert.equal(turn.bytes, 350);
  assert.equal(turn.exceeded, false);
  assert.equal(io.totalWrites, 3);
  assert.equal(io.totalBytes, 350);
  // Le prochain tour repart de zero.
  io.startTurn();
  assert.equal(io.endTurn().writes, 0);
});

test('hot file : N writes sur le meme fichier dans la fenetre -> hotFiles', () => {
  const io = new IoGuard({ hotWrites: 3, hotWindowMs: 1000 });
  const t0 = 1000;
  io.recordWrite('/chaud', 10, t0);
  io.recordWrite('/chaud', 10, t0 + 100);
  io.recordWrite('/chaud', 10, t0 + 200);
  // Hors fenêtre : ne compte pas.
  io.recordWrite('/froid', 10, t0 + 5000);
  io.recordWrite('/froid', 10, t0 + 5100);
  // À t0+200, /chaud est dans sa fenêtre (3 stamps), /froid n'existe pas encore.
  const hot = io.hotFiles(t0 + 200);
  assert.deepEqual(hot.map((h) => h.path), ['/chaud']);
  assert.equal(hot[0].writes, 3);
  // Plus tard, la fenêtre a balayé /chaud : plus hot.
  assert.deepEqual(io.hotFiles(t0 + 6000).map((h) => h.path), []);
});

test('rate-limit par fichier par tour : rateLimited bloque au-dela du seuil', () => {
  const io = new IoGuard({ maxWritesPerFilePerTurn: 2 });
  io.startTurn();
  assert.equal(io.rateLimited('/x'), false);
  io.recordWrite('/x', 1);
  assert.equal(io.rateLimited('/x'), false);
  io.recordWrite('/x', 1);
  assert.equal(io.rateLimited('/x'), true);
  // Un autre fichier n'est pas affecté, et un nouveau tour reset.
  assert.equal(io.rateLimited('/y'), false);
  io.startTurn();
  assert.equal(io.rateLimited('/x'), false);
});

test('overWarnThreshold se declenche au-dela du seuil de session', () => {
  const io = new IoGuard({ warnMb: 1 });
  assert.equal(io.overWarnThreshold(), false);
  io.recordWrite('/gros', 2 * 1024 * 1024);
  assert.equal(io.overWarnThreshold(), true);
});

test('summary mentionne totaux, no-ops et hot files', () => {
  const io = new IoGuard({ hotWrites: 2, hotWindowMs: 10_000 });
  const t0 = Date.now();
  io.startTurn();
  io.recordWrite('/a', 2048, t0);
  io.recordWrite('/a', 2048, t0 + 1);
  io.recordNoop('/b');
  const s = io.summary();
  assert.match(s, /2 écriture\(s\), 4\.0 Ko/);
  assert.match(s, /no-ops\s+: 1/);
  assert.match(s, /hot files/);
  assert.match(s, /\/a/);
});

test('write_file avec contenu identique = no-op, zero écriture disque', async () => {
  const cwd = await sandbox();
  await writeFile(join(cwd, 'f.txt'), 'hello', 'utf8');
  const io = new IoGuard();
  const ctx = { cwd, maxOutputChars: 10_000, io };
  const res = await tool('write_file').run({ path: 'f.txt', content: 'hello' }, ctx);
  assert.equal(res.meta?.noop, true);
  assert.match(res.content, /rien d'ecrit/);
  assert.equal(io.totalWrites, 0);
  assert.equal(io.noops, 1);
});

test('write_file normal = une écriture atomique, aucun fichier temporaire restant', async () => {
  const cwd = await sandbox();
  const io = new IoGuard();
  const ctx = { cwd, maxOutputChars: 10_000, io };
  await tool('write_file').run({ path: 'sub/f.txt', content: 'abc' }, ctx);
  assert.equal(io.totalWrites, 1);
  assert.equal(io.totalBytes, 3);
  assert.equal(await readFile(join(cwd, 'sub/f.txt'), 'utf8'), 'abc');
  const leftovers = (await readdir(join(cwd, 'sub'))).filter((f) => f.includes('.tmp-'));
  assert.deepEqual(leftovers, []);
});

test('edit_file qui aboutit au meme contenu = no-op', async () => {
  const cwd = await sandbox();
  await writeFile(join(cwd, 'f.txt'), 'aaa', 'utf8');
  const io = new IoGuard();
  const ctx = { cwd, maxOutputChars: 10_000, io };
  const res = await tool('edit_file').run({ path: 'f.txt', old_string: 'aaa', new_string: 'aaa' }, ctx);
  assert.equal(res.meta?.noop, true);
  assert.equal(io.totalWrites, 0);
});

test('rate-limit : au-dela de N writes sur le meme fichier dans le tour, edit_file refuse', async () => {
  const cwd = await sandbox();
  await writeFile(join(cwd, 'f.txt'), '0', 'utf8');
  const io = new IoGuard({ maxWritesPerFilePerTurn: 2 });
  const ctx = { cwd, maxOutputChars: 10_000, io };
  io.startTurn();
  const r1 = await tool('edit_file').run({ path: 'f.txt', old_string: '0', new_string: '1' }, ctx);
  const r2 = await tool('edit_file').run({ path: 'f.txt', old_string: '1', new_string: '2' }, ctx);
  const r3 = await tool('edit_file').run({ path: 'f.txt', old_string: '2', new_string: '3' }, ctx);
  assert.equal(r1.isError, undefined);
  assert.equal(r2.isError, undefined);
  assert.equal(r3.isError, true);
  assert.match(r3.content, /rate-limit I\/O/);
  // Le fichier n'a pas été modifié par le 3e appel.
  assert.equal(await readFile(join(cwd, 'f.txt'), 'utf8'), '2');
});

test('intégration : boucle mock, write + no-op, session flushée, rapport I/O', async () => {
  const cwd = await sandbox();
  const provider = createMockProvider([
    {
      kind: 'tools',
      calls: [
        { name: 'write_file', args: { path: 'f.txt', content: 'hello' } },
        { name: 'write_file', args: { path: 'f.txt', content: 'hello' } }, // identique -> no-op
      ],
    },
    { kind: 'text', text: 'done' },
  ]);
  const io = new IoGuard();
  const session = await SessionStore.create(await sandbox(), { cwd, provider: 'mock', model: 'mock-1' });
  const agent = createAgent({
    provider,
    model: 'mock-1',
    tools: createDefaultTools(),
    systemPrompt: 'test',
    cwd,
    session,
    io,
    policy: createPolicy('auto'),
  });
  let stop = '';
  for await (const ev of agent.send('ecris deux fois le meme fichier')) {
    if (ev.type === 'done') stop = ev.stopReason;
  }
  assert.equal(stop, 'completed');
  assert.equal(await readFile(join(cwd, 'f.txt'), 'utf8'), 'hello');
  assert.equal(io.totalWrites, 1, 'une seule écriture réelle');
  assert.equal(io.noops, 1, 'le doublon a été évité');
  // Le finally du send a flushé la session : user + assistant + 2 tools + assistant.
  const lines = (await readFile(session.file, 'utf8')).trim().split('\n');
  assert.ok(lines.length >= 5, `session flushée (${lines.length} lignes)`);
  assert.match(io.summary(), /no-ops\s+: 1/);
});

test('log bash : une commande bash exécutée par l\'agent est loggée dans la session', async () => {
  const cwd = await sandbox();
  const provider = createMockProvider([
    { kind: 'tools', calls: [{ name: 'bash', args: { command: 'echo hello' } }] },
    { kind: 'text', text: 'done' },
  ]);
  const session = await SessionStore.create(await sandbox(), { cwd, provider: 'mock', model: 'mock-1' });
  const agent = createAgent({
    provider,
    model: 'mock-1',
    tools: createDefaultTools(),
    systemPrompt: 'test',
    cwd,
    session,
    policy: createPolicy('auto'),
  });
  for await (const _ of agent.send('dis hello')) {
    // consomme la boucle
  }
  assert.equal(session.bashLog.length, 1);
  assert.equal(session.bashLog[0].cmd, 'echo hello');
  assert.equal(session.bashLog[0].code, 0);
  assert.ok(session.bashLog[0].outBytes > 0);
  assert.ok(session.bashLog[0].ms >= 0);
  // Persisté dans le JSONL (flush du finally) et relu au open.
  const raw = await readFile(session.file, 'utf8');
  assert.match(raw, /"t":"bash"/);
  const reopened = await SessionStore.open(join(session.file, '..'), session.id);
  assert.equal(reopened.bashLog.length, 1);
  assert.equal(reopened.bashLog[0].cmd, 'echo hello');
});

test('recordBash + rewrite : le log bash survit à une compaction', async () => {
  const dir = await sandbox();
  const session = await SessionStore.create(dir, { cwd: dir, provider: 'mock', model: 'm' });
  session.recordBash({ cmd: 'npm test', code: 0, ms: 1200, outBytes: 4096, timedOut: false });
  await session.appendMessage({ role: 'user', content: 'x' });
  await session.rewrite([{ role: 'user', content: 'resume' }]);
  const reopened = await SessionStore.open(dir, session.id);
  assert.equal(reopened.bashLog.length, 1);
  assert.equal(reopened.bashLog[0].cmd, 'npm test');
});
