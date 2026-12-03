import { test } from 'node:test';
import assert from 'node:assert/strict';
import { fitContext, splitSegments } from '../src/harness/context.ts';
import { estimateConversationTokens } from '../src/harness/tokens.ts';
import type { Message } from '../src/core/types.ts';

function conversation(): Message[] {
  const messages: Message[] = [{ role: 'system', content: 'systeme' }];
  messages.push({ role: 'user', content: 'question 1' });
  messages.push({ role: 'assistant', content: 'je grep', toolCalls: [{ id: 'c1', name: 'grep', argsJson: '{}' }] });
  messages.push({ role: 'tool', toolCallId: 'c1', name: 'grep', content: 'x'.repeat(20_000) });
  for (let i = 0; i < 10; i += 1) {
    messages.push({ role: 'user', content: `question ${i + 2} ${'y'.repeat(400)}` });
    messages.push({ role: 'assistant', content: `reponse ${i + 2} ${'z'.repeat(400)}` });
  }
  return messages;
}

test('splitSegments garde le systeme a part et coupe sur les messages user', () => {
  const { system, segments } = splitSegments(conversation());
  assert.equal(system.length, 1);
  assert.equal(segments.length, 11);
  assert.equal(segments[0][0].role, 'user');
  assert.equal(segments[0][2].role, 'tool');
});

test('sous le budget, rien ne change', () => {
  const messages = conversation();
  const plan = fitContext(messages, { budget: 1_000_000 });
  assert.equal(plan.changed, false);
  assert.deepEqual(plan.messages, messages);
  assert.equal(plan.droppedSegments, 0);
  assert.equal(plan.truncatedToolResults, 0);
});

test('passe 1 : un gros resultat d outil est tronque avant tout abandon', () => {
  const messages = conversation();
  const plan = fitContext(messages, { budget: 6_000, keepRecentSegments: 2 });
  assert.equal(plan.truncatedToolResults, 1);
  assert.equal(plan.droppedSegments, 0);
  assert.ok(plan.afterTokens <= 6_000, `apres=${plan.afterTokens}`);
  const tool = plan.messages.find((m) => m.role === 'tool');
  assert.ok(tool && tool.content.length < 20_000);
  assert.match(tool.content, /tronque par le harness/);
});

test('passe 2 : budget serre -> segments anciens abandonnes, recents gardes', () => {
  const messages = conversation();
  const plan = fitContext(messages, { budget: 900, keepRecentSegments: 2 });
  assert.ok(plan.droppedSegments > 0);
  assert.ok(plan.afterTokens <= 900, `apres=${plan.afterTokens}`);
  assert.equal(plan.messages[0].role, 'system');
  const lastUser = [...plan.messages].reverse().find((m) => m.role === 'user');
  assert.match(lastUser!.content, /question 11/);
});

test('jamais de message tool orphelin, jamais de systeme supprime', () => {
  const plan = fitContext(conversation(), { budget: 900, keepRecentSegments: 2 });
  const callIds = new Set<string>();
  for (const message of plan.messages) {
    if (message.role === 'assistant') for (const call of message.toolCalls ?? []) callIds.add(call.id);
  }
  const orphans = plan.messages.filter((m) => m.role === 'tool' && !callIds.has(m.toolCallId));
  assert.equal(orphans.length, 0);
  assert.equal(plan.messages.filter((m) => m.role === 'system').length, 1);
});

test('la troncature ne boucle pas et ne s applique qu une fois par message', () => {
  const messages: Message[] = [
    { role: 'user', content: 'go' },
    { role: 'assistant', content: '', toolCalls: [{ id: 'c', name: 'bash', argsJson: '{}' }] },
    { role: 'tool', toolCallId: 'c', name: 'bash', content: 'a'.repeat(50_000) },
  ];
  const plan = fitContext(messages, { budget: 1_000, keepRecentSegments: 2, toolResultCapTokens: 100 });
  assert.equal(plan.truncatedToolResults, 1);
  assert.ok(plan.messages[2].role === 'tool');
  assert.equal(plan.messages[2].content.match(/tronque par le harness/g)?.length, 1);
});

test('un budget inatteignable est signale plutot que masque', () => {
  const messages: Message[] = [
    { role: 'system', content: 's'.repeat(4000) },
    { role: 'user', content: 'u'.repeat(4000) },
  ];
  const plan = fitContext(messages, { budget: 100, keepRecentSegments: 1 });
  assert.equal(plan.overBudget, true);
  assert.ok(estimateConversationTokens(plan.messages) > 100);
});
