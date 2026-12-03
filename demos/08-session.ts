/**
 * DEMO 8 — Sessions : survivre a un arret.
 *
 * On joue un tour avec persistance, puis on ROUVRE la session comme le ferait
 * `--resume` : l'historique est reconstruit depuis le JSONL, sans relancer le
 * modele. C'est le mecanisme qui permet de reprendre un travail le lendemain.
 *
 *   node demos/08-session.ts
 */

import { mkdtemp } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { readFile } from 'node:fs/promises';
import { createAgent } from '../src/harness/agent.ts';
import { createMockProvider } from '../src/core/providers/mock.ts';
import { createPolicy } from '../src/harness/permissions.ts';
import { SessionStore } from '../src/harness/session.ts';
import { createDefaultTools } from '../src/harness/tools/index.ts';

const dir = await mkdtemp(join(tmpdir(), 'harness-sessions-'));
const cwd = await mkdtemp(join(tmpdir(), 'harness-work-'));
console.log(`sessions: ${dir}\ntravail : ${cwd}\n`);

const session = await SessionStore.create(dir, { cwd, provider: 'mock', model: 'mock-1' });
console.log(`session creee: ${session.id}`);

const agent = createAgent({
  provider: createMockProvider([
    { kind: 'tools', calls: [{ name: 'write_file', args: { path: 'a.txt', content: 'contenu persistant\n' } }] },
    { kind: 'text', text: 'a.txt cree.' },
  ]),
  model: 'mock-1',
  tools: createDefaultTools(),
  systemPrompt: 'agent de demo',
  cwd,
  policy: createPolicy('yolo'),
  session,
});

for await (const event of agent.send('Cree a.txt')) {
  if (event.type === 'done') console.log(`[done] ${event.stopReason}`);
}

// Un evenement hors messages : les notes libres de la session.
await session.addNote('reprise prevue pour verifier le replay');

console.log('\n--- fichier JSONL (append-only) ---');
for (const line of (await readFile(session.file, 'utf8')).trim().split('\n')) {
  console.log(line.slice(0, 150));
}

console.log('\n--- liste des sessions ---');
console.log(await SessionStore.list(dir));

console.log('\n--- reouverture (equivalent de --resume) ---');
const reopened = await SessionStore.open(dir, session.id);
console.log(`messages rejoues: ${reopened.messages.length}`);
for (const message of reopened.messages) {
  const body = message.role === 'assistant' ? message.content || '(outil)' : message.content;
  console.log(`  ${message.role.padEnd(9)} ${String(body).slice(0, 60).replace(/\n/g, ' ')}`);
}
console.log(`usage cumule: in=${reopened.usage.inputTokens} out=${reopened.usage.outputTokens}`);
console.log(`notes: ${reopened.notes.join(' | ')}`);

console.log('\nLe prompt systeme n est PAS stocke: il est reconstruit au demarrage.');
console.log('Ainsi, ameliorer le prompt n oblige pas a migrer les anciennes sessions.');
