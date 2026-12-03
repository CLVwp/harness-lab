/**
 * DEMO 5 — La boucle complete, hors ligne.
 *
 * Le provider mock joue un scenario : il demande d'ecrire un fichier, puis de
 * le relire, puis conclut. On voit donc la boucle entiere (appel -> outil ->
 * resultat -> nouvel appel) sans modele ni reseau, donc de facon reproductible.
 *
 *   node demos/05-boucle.ts
 */

import { mkdtemp, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createAgent } from '../src/harness/agent.ts';
import { createMockProvider } from '../src/core/providers/mock.ts';
import { createPolicy } from '../src/harness/permissions.ts';
import { createDefaultTools } from '../src/harness/tools/index.ts';

const cwd = await mkdtemp(join(tmpdir(), 'harness-loop-'));
console.log(`bac a sable: ${cwd}\n`);

const provider = createMockProvider([
  {
    kind: 'tools',
    text: 'Je cree le fichier puis je le relis. ',
    calls: [
      { name: 'write_file', args: { path: 'notes.md', content: '# Notes\n\nLa boucle fonctionne.\n' } },
      { name: 'read_file', args: { path: 'notes.md' } },
    ],
  },
  { kind: 'text', text: 'Fichier cree et relu: notes.md contient bien le titre et une phrase.' },
]);

const agent = createAgent({
  provider,
  model: 'mock-1',
  tools: createDefaultTools(),
  systemPrompt: 'Tu es un agent de code de demonstration.',
  cwd,
  maxSteps: 6,
  policy: createPolicy('yolo'),
  approve: async () => true,
});

for await (const event of agent.send('Cree notes.md avec un titre, puis verifie son contenu.')) {
  switch (event.type) {
    case 'turn_start':
      console.log(`\n=== iteration ${event.step} ===`);
      break;
    case 'text':
      process.stdout.write(event.delta);
      break;
    case 'tool_request':
      console.log(`\n  -> outil ${event.call.name} args=${event.call.argsJson}`);
      break;
    case 'tool_result':
      console.log(`  <- ${event.ok ? 'ok' : 'erreur'} (${event.ms} ms) ${event.preview}`);
      break;
    case 'usage':
      console.log(`  [usage] ${event.budget}`);
      break;
    case 'context':
      console.log(`  [contexte] ${event.beforeTokens} -> ${event.afterTokens}`);
      break;
    case 'notice':
      console.log(`  [${event.level}] ${event.text}`);
      break;
    case 'done':
      console.log(`\n[done] ${event.stopReason} apres ${event.steps} iteration(s)`);
      break;
  }
}

console.log('\n--- transcript final (ce que le modele recoit a chaque tour) ---');
for (const message of agent.messages) {
  if (message.role === 'assistant') {
    const calls = message.toolCalls?.map((c) => `${c.name}(${c.argsJson})`).join(', ') ?? '';
    console.log(`assistant: ${JSON.stringify(message.content.trim())}${calls ? ` | tool_calls: ${calls}` : ''}`);
  } else if (message.role === 'tool') {
    console.log(`  tool[${message.name}]: ${message.content.split('\n')[0].slice(0, 70)}...`);
  } else {
    console.log(`${message.role}: ${message.content.slice(0, 70)}`);
  }
}

console.log(`\nfichier sur disque:\n${(await readFile(join(cwd, 'notes.md'), 'utf8')).trim()}`);
console.log(`\n${provider.calls.length} appels provider pour 2 outils executes.`);
