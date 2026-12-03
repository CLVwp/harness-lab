/**
 * DEMO 6 — Saturation et troncature du contexte.
 *
 * On fabrique une conversation absurde (un grep de 39 000 caracteres, puis
 * 20 tours) et on regarde `fitContext` la ramener sous budget, dans l'ordre
 * prevu :
 *   passe 1 : tronquer les gros resultats d'outils
 *   passe 2 : abandonner les segments les plus anciens
 *   passe 3 : compaction par resume LLM (hors demo, cf. compaction.ts)
 *
 *   node demos/06-contexte.ts
 */

import { fitContext } from '../src/harness/context.ts';
import { estimateConversationTokens } from '../src/harness/tokens.ts';
import type { Message } from '../src/core/types.ts';

const messages: Message[] = [{ role: 'system', content: 'Tu es un agent de code. Regles: lire avant ecrire.' }];

messages.push({ role: 'user', content: 'Trouve toutes les occurrences de TODO et corrige-les.' });
messages.push({
  role: 'assistant',
  content: 'Je lance un grep.',
  toolCalls: [{ id: 'c1', name: 'grep', argsJson: '{"pattern":"TODO"}' }],
});
messages.push({
  role: 'tool',
  toolCallId: 'c1',
  name: 'grep',
  content: 'src/big.ts:12: // TODO: refactor\n'.repeat(1200),
});

for (let i = 0; i < 20; i += 1) {
  messages.push({ role: 'user', content: `Tour ${i}: continue l'analyse du module ${i}.` });
  messages.push({
    role: 'assistant',
    content: `J'ai lu le module ${i}. Rien de bloquant, deux TODO mineurs. `.repeat(6),
  });
}
messages.push({ role: 'user', content: 'Derniere question: resume ce que tu as trouve.' });

function report(budget: number, keepRecentSegments: number): void {
  const before = estimateConversationTokens(messages);
  console.log(`\n=== budget ${budget} tokens — depart: ${messages.length} messages, ~${before} tokens ===`);

  const plan = fitContext(messages, { budget, keepRecentSegments });
  console.log(`avant          : ${plan.beforeTokens} tokens`);
  console.log(`apres          : ${plan.afterTokens} tokens`);
  console.log(`outils tronques: ${plan.truncatedToolResults}`);
  console.log(`segments jetes : ${plan.droppedSegments}`);
  console.log(`messages       : ${messages.length} -> ${plan.messages.length}`);
  console.log(`sous budget    : ${!plan.overBudget}`);

  const callIds = new Set<string>();
  for (const message of plan.messages) {
    if (message.role === 'assistant') for (const call of message.toolCalls ?? []) callIds.add(call.id);
  }
  const orphans = plan.messages.filter((m) => m.role === 'tool' && !callIds.has(m.toolCallId));
  console.log(
    orphans.length === 0
      ? 'integrite      : aucun message tool orphelin (conversation valide)'
      : `integrite      : ${orphans.length} ORPHELIN(S)`,
  );

  console.log('debut conserve :');
  for (const message of plan.messages.slice(0, 3)) {
    console.log(`  ${message.role.padEnd(9)} ${message.content.slice(0, 52).replace(/\n/g, ' ')}...`);
  }
  console.log('fin conservee  :');
  for (const message of plan.messages.slice(-2)) {
    console.log(`  ${message.role.padEnd(9)} ${message.content.slice(0, 52).replace(/\n/g, ' ')}...`);
  }
}

report(4000, 2); // la passe 1 suffit : le gros resultat d'outil absorbe tout
report(1400, 2); // il faut aussi sacrifier des segments anciens

console.log('\nLe prompt systeme n est jamais supprime, et les messages tool ne sont jamais orphelins.');
console.log('Si le budget reste insuffisant: compaction par resume LLM (src/harness/compaction.ts).');
