import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createAgent, type AgentEvent, type AgentOptions } from '../src/harness/agent.ts';
import { createMockProvider, type MockTurn } from '../src/core/providers/mock.ts';
import { createPolicy, setMode } from '../src/harness/permissions.ts';
import { createDefaultTools } from '../src/harness/tools/index.ts';

async function sandbox(): Promise<string> {
  return mkdtemp(join(tmpdir(), 'harness-agent-'));
}

async function collect(agent: ReturnType<typeof createAgent>, input: string, signal?: AbortSignal): Promise<AgentEvent[]> {
  const events: AgentEvent[] = [];
  for await (const event of agent.send(input, signal ? { signal } : {})) events.push(event);
  return events;
}

function makeAgent(turns: MockTurn[], cwd: string, extra: Partial<AgentOptions> = {}) {
  return createAgent({
    provider: createMockProvider(turns),
    model: 'mock-1',
    tools: createDefaultTools(),
    systemPrompt: 'test',
    cwd,
    policy: createPolicy('yolo'),
    ...extra,
  });
}

test('boucle complete : outil execute, resultat renvoye, puis conclusion', async () => {
  const cwd = await sandbox();
  const agent = makeAgent(
    [
      { kind: 'tools', calls: [{ name: 'write_file', args: { path: 'a.txt', content: 'contenu' } }] },
      { kind: 'text', text: 'fichier ecrit' },
    ],
    cwd,
  );

  const events = await collect(agent, 'ecris a.txt');

  assert.deepEqual(
    events.filter((e) => e.type === 'tool_request').map((e) => (e as { call: { name: string } }).call.name),
    ['write_file'],
  );
  const result = events.find((e) => e.type === 'tool_result') as { ok: boolean } | undefined;
  assert.equal(result?.ok, true);

  const done = events.at(-1) as { type: string; stopReason: string; steps: number };
  assert.equal(done.type, 'done');
  assert.equal(done.stopReason, 'completed');
  assert.equal(done.steps, 2);

  const roles = agent.messages.map((m) => m.role);
  assert.deepEqual(roles, ['system', 'user', 'assistant', 'tool', 'assistant']);
  const tool = agent.messages[3];
  assert.equal(tool.role, 'tool');
  if (tool.role === 'tool') {
    assert.equal(tool.name, 'write_file');
    assert.equal(tool.toolCallId, 'mock_1_0');
  }
});

test('un outil inconnu produit un message tool en erreur, pas un crash', async () => {
  const cwd = await sandbox();
  const agent = makeAgent(
    [
      { kind: 'tools', calls: [{ name: 'outil_fantome' }] },
      { kind: 'text', text: 'je corrige' },
    ],
    cwd,
  );

  const events = await collect(agent, 'fais un truc');
  const result = events.find((e) => e.type === 'tool_result') as { ok: boolean; preview: string } | undefined;
  assert.equal(result?.ok, false);
  assert.match(result!.preview, /outil inconnu/);

  const toolMessage = agent.messages.find((m) => m.role === 'tool');
  assert.equal(toolMessage?.role === 'tool' && toolMessage.isError, true);
  assert.equal((events.at(-1) as { stopReason: string }).stopReason, 'completed');
});

test('des arguments invalides reviennent au modele comme erreur d outil', async () => {
  const cwd = await sandbox();
  const agent = makeAgent(
    [
      { kind: 'tools', calls: [{ name: 'read_file', args: { path: 42 } }] },
      { kind: 'text', text: 'ok' },
    ],
    cwd,
  );

  const events = await collect(agent, 'lis');
  const result = events.find((e) => e.type === 'tool_result') as { ok: boolean; preview: string } | undefined;
  assert.equal(result?.ok, false);
  assert.match(result!.preview, /arguments invalides/);
});

test('une permission refusee devient une erreur d outil et la boucle continue', async () => {
  const cwd = await sandbox();
  const agent = makeAgent(
    [
      { kind: 'tools', calls: [{ name: 'write_file', args: { path: 'x.txt', content: 'x' } }] },
      { kind: 'text', text: 'je ne peux pas ecrire' },
    ],
    cwd,
    { policy: createPolicy('read-only') },
  );

  const events = await collect(agent, 'ecris');
  const result = events.find((e) => e.type === 'tool_result') as { ok: boolean; preview: string } | undefined;
  assert.equal(result?.ok, false);
  assert.match(result!.preview, /refuse/);
  assert.equal((events.at(-1) as { stopReason: string }).stopReason, 'completed');
});

test('changer le mode apres createAgent suffit : l agent relit la meme politique', async () => {
  const cwd = await sandbox();
  const policy = createPolicy('default');
  const agent = makeAgent(
    [
      { kind: 'tools', calls: [{ name: 'write_file', args: { path: 'y.txt', content: 'y' } }] },
      { kind: 'text', text: 'ecrit' },
    ],
    cwd,
    { policy },
  );

  // Aucun approbateur cable : en 'default' ce serait un refus.
  setMode(policy, 'accept');
  const events = await collect(agent, 'ecris');
  const result = events.find((e) => e.type === 'tool_result') as { ok: boolean } | undefined;
  assert.equal(result?.ok, true);
});

test('maxSteps borne la boucle', async () => {
  const cwd = await sandbox();
  const turns: MockTurn[] = Array.from({ length: 5 }, () => ({
    kind: 'tools' as const,
    calls: [{ name: 'list_dir', args: {} }],
  }));
  const agent = makeAgent(turns, cwd, { maxSteps: 3 });

  const events = await collect(agent, 'boucle');
  const done = events.at(-1) as { stopReason: string; steps: number };
  assert.equal(done.stopReason, 'max_steps');
  assert.equal(done.steps, 3);
});

test('le budget de tokens arrete proprement', async () => {
  const cwd = await sandbox();
  const agent = makeAgent([{ kind: 'tools', calls: [{ name: 'list_dir', args: {} }], usage: { inputTokens: 1600, outputTokens: 0 } }], cwd, {
    tokenBudget: 1500,
  });

  const events = await collect(agent, 'go');
  const done = events.at(-1) as { stopReason: string };
  assert.equal(done.stopReason, 'budget');
});

test('une erreur provider arretent la boucle avec stopReason=error', async () => {
  const cwd = await sandbox();
  const agent = makeAgent([{ kind: 'error', error: 'auth', status: 401 }], cwd);

  const events = await collect(agent, 'go');
  const notices = events.filter((e) => e.type === 'notice') as { level: string; text: string }[];
  assert.equal(notices.at(-1)?.level, 'error');
  assert.match(notices.at(-1)!.text, /auth/);
  assert.equal((events.at(-1) as { stopReason: string }).stopReason, 'error');
});

test('une annulation avant le premier appel produit stopReason=aborted', async () => {
  const cwd = await sandbox();
  const agent = makeAgent([{ kind: 'text', text: 'jamais' }], cwd);
  const controller = new AbortController();
  controller.abort();

  const events = await collect(agent, 'go', controller.signal);
  assert.equal((events.at(-1) as { stopReason: string }).stopReason, 'aborted');
});

test('un contexte trop large declenche un evenement context avant l appel', async () => {
  const cwd = await sandbox();
  const big = 'a'.repeat(40_000);
  const agent = makeAgent([{ kind: 'text', text: 'fini' }], cwd, {
    contextBudget: 2_000,
    reserveOutput: 500,
    tools: createDefaultTools(),
  });
  agent.messages.push({ role: 'user', content: big });
  agent.messages.push({ role: 'assistant', content: big });

  const events = await collect(agent, 'question courte');
  const context = events.find((e) => e.type === 'context') as
    | { beforeTokens: number; afterTokens: number }
    | undefined;
  assert.ok(context);
  assert.ok(context!.afterTokens < context!.beforeTokens);
});

test('compact remplace les vieux segments par un resume', async () => {
  const cwd = await sandbox();
  const agent = makeAgent(
    [
      { kind: 'text', text: 'resume factice' },
    ],
    cwd,
  );
  for (let i = 0; i < 4; i += 1) {
    agent.messages.push({ role: 'user', content: `tour ${i} ${'u'.repeat(2000)}` });
    agent.messages.push({ role: 'assistant', content: `reponse ${i} ${'a'.repeat(2000)}` });
  }

  const result = await agent.compact();
  assert.ok(result);
  assert.ok(result!.summarizedSegments > 0);
  assert.ok(result!.after < result!.before);
  const summary = agent.messages.find((m) => m.role === 'user' && m.content.includes('RESUME'));
  assert.ok(summary);
});

test('compact ne fait rien sur un historique court', async () => {
  const cwd = await sandbox();
  const agent = makeAgent([{ kind: 'text', text: 'x' }], cwd);
  agent.messages.push({ role: 'user', content: 'une question' });
  assert.equal(await agent.compact(), null);
});
