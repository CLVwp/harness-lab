import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { dispatchCommand, COMMANDS, type CommandContext } from '../src/cli/commands.ts';
import { createAgent } from '../src/harness/agent.ts';
import { createMockProvider } from '../src/core/providers/mock.ts';
import { createPolicy } from '../src/harness/permissions.ts';
import { SessionStore } from '../src/harness/session.ts';
import { createDefaultTools } from '../src/harness/tools/index.ts';

async function setup(turns = 3): Promise<CommandContext> {
  const dir = await mkdtemp(join(tmpdir(), 'harness-cmd-sess-'));
  const cwd = await mkdtemp(join(tmpdir(), 'harness-cmd-work-'));
  const session = await SessionStore.create(dir, { cwd, provider: 'mock', model: 'mock-1' });
  const policy = createPolicy('read-only');
  const agent = createAgent({
    provider: createMockProvider([{ kind: 'text', text: 'RESUME FACTICE' }]),
    model: 'mock-1',
    tools: createDefaultTools(),
    systemPrompt: 'SYSTEME',
    cwd,
    policy,
    session,
  });
  for (let i = 0; i < turns; i += 1) {
    agent.messages.push({ role: 'user', content: `tour ${i} ${'u'.repeat(600)}` });
    agent.messages.push({ role: 'assistant', content: `reponse ${i} ${'a'.repeat(600)}` });
  }
  return {
    agent,
    tools: createDefaultTools(),
    sessionRef: { current: session },
    resumeSession: async (id) => `resume factice: ${id}`,
    provider: 'mock',
    model: 'mock-1',
    contextBudget: 4000,
    cwd,
    sessionDir: dir,
    policy,
  };
}

test('/help liste toutes les commandes', async () => {
  const ctx = await setup();
  const result = await dispatchCommand('/help', ctx);
  const text = result?.render ?? '';
  for (const name of Object.keys(COMMANDS)) assert.ok(text.includes(name), `manque ${name}`);
});

test('une commande inconnue renvoie null', async () => {
  const ctx = await setup();
  assert.equal(await dispatchCommand('/nope', ctx), null);
});

test('/tools liste les outils', async () => {
  const ctx = await setup();
  const text = (await dispatchCommand('/tools', ctx))?.render ?? '';
  assert.ok(text.includes('read_file'));
  assert.ok(text.includes('lecture'));
  assert.ok(text.includes('ecriture'));
});

test('/context expose tokens, budget et session', async () => {
  const ctx = await setup();
  const text = (await dispatchCommand('/context', ctx))?.render ?? '';
  assert.match(text, /messages\s+:\s+7/);
  assert.match(text, /budget 4000/);
  assert.match(text, /read-only/);
  assert.ok(text.includes(ctx.sessionRef.current!.id));
});

test('/compact resume les vieux tours et reecrit la session', async () => {
  const ctx = await setup(3);
  const before = ctx.agent.messages.length;

  const text = (await dispatchCommand('/compact', ctx))?.render ?? '';
  assert.match(text, /compaction: \d+ -> \d+ tokens/);
  assert.ok(ctx.agent.messages.length < before);

  // Le resume est present, le systeme aussi, et le JSONL ne contient pas le systeme.
  assert.ok(ctx.agent.messages.some((m) => m.content.includes('RESUME FACTICE')));
  assert.equal(ctx.agent.messages[0].role, 'system');

  const raw = await readFile(ctx.sessionRef.current!.file, 'utf8');
  assert.ok(!raw.includes('SYSTEME'), 'le prompt systeme ne doit pas etre persiste');
});

test('/compact explique le no-op quand il y a moins de 3 segments', async () => {
  const ctx = await setup(1);
  const text = (await dispatchCommand('/compact', ctx))?.render ?? '';
  assert.match(text, /rien a compacter/);
  assert.match(text, /il en faut donc 3/);
});

test('/clear vide la conversation mais garde le systeme', async () => {
  const ctx = await setup(2);
  const text = (await dispatchCommand('/clear', ctx))?.render ?? '';
  assert.match(text, /conversation videe/);
  assert.equal(ctx.agent.messages.length, 1);
  assert.equal(ctx.agent.messages[0].role, 'system');

  const reopened = await SessionStore.open(ctx.sessionDir, ctx.sessionRef.current!.id);
  assert.equal(reopened.messages.length, 0);
});

test('/exit demande la sortie, /sessions liste les sessions', async () => {
  const ctx = await setup(1);
  assert.equal((await dispatchCommand('/exit', ctx))?.exit, true);
  const text = (await dispatchCommand('/sessions', ctx))?.render ?? '';
  assert.ok(text.includes(ctx.sessionRef.current!.id));
});

test('/mode change le mode de permissions, /context le refleter', async () => {
  const ctx = await setup();
  assert.match((await dispatchCommand('/mode', ctx))?.render ?? '', /mode actuel: read-only/);

  assert.match((await dispatchCommand('/mode yolo', ctx))?.render ?? '', /mode: auto/);
  assert.equal(ctx.policy.mode, 'auto');
  assert.equal(ctx.policy.default, 'allow', "l'agent lit la meme reference, pas une copie");

  assert.match((await dispatchCommand('/context', ctx))?.render ?? '', /permissions   : auto/);

  assert.match((await dispatchCommand('/mode nope', ctx))?.render ?? '', /mode inconnu/);
  assert.equal(ctx.policy.mode, 'auto', 'un mode inconnu ne change rien');
});

test('/bash affiche l\'historique des commandes avec stats', async () => {
  const ctx = await setup(1);
  assert.match((await dispatchCommand('/bash', ctx))?.render ?? '', /aucune commande/);

  ctx.sessionRef.current!.recordBash({ cmd: 'npm test', code: 0, ms: 1200, outBytes: 4096, timedOut: false });
  ctx.sessionRef.current!.recordBash({ cmd: 'git pus', code: 1, ms: 300, outBytes: 128, timedOut: false });
  const text = (await dispatchCommand('/bash', ctx))?.render ?? '';
  assert.match(text, /2 commande\(s\)/);
  assert.match(text, /durée cumulée 1\.5 s/);
  assert.match(text, /npm test/);
  assert.match(text, /\[ko\(1\)\]/);
  assert.match(text, /plus longues/);
  assert.match(text, /récentes/);
});
