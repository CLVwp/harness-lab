import { test } from 'node:test';
import assert from 'node:assert/strict';
import { addUsage, calibrate, estimateConversationTokens, estimateMessageTokens, estimateTokens } from '../src/harness/tokens.ts';
import { TokenBudget } from '../src/harness/budget.ts';
import type { Message } from '../src/core/types.ts';

test('estimateTokens croit avec la longueur et compte au moins 1 token', () => {
  assert.equal(estimateTokens(''), 0);
  assert.equal(estimateTokens('a'), 1);
  assert.ok(estimateTokens('a'.repeat(360)) > estimateTokens('a'.repeat(36)));
});

test('un assistant avec tool calls coute plus que son texte seul', () => {
  const plain: Message = { role: 'assistant', content: 'x'.repeat(100) };
  const withCall: Message = {
    role: 'assistant',
    content: 'x'.repeat(100),
    toolCalls: [{ id: 'c1', name: 'read_file', argsJson: '{"path":"src/main.ts"}' }],
  };
  assert.ok(estimateMessageTokens(withCall) > estimateMessageTokens(plain));
});

test('estimateConversationTokens somme les messages', () => {
  const messages: Message[] = [
    { role: 'system', content: 'regles' },
    { role: 'user', content: 'fais quelque chose' },
  ];
  assert.equal(
    estimateConversationTokens(messages),
    estimateMessageTokens(messages[0]) + estimateMessageTokens(messages[1]),
  );
});

test('addUsage et calibrate', () => {
  assert.deepEqual(addUsage({ inputTokens: 1, outputTokens: 2 }, { inputTokens: 3, outputTokens: 4 }), {
    inputTokens: 4,
    outputTokens: 6,
  });
  const messages: Message[] = [{ role: 'user', content: 'a'.repeat(360) }];
  const estimated = estimateConversationTokens(messages);
  assert.ok(Math.abs(calibrate(messages, estimated) - 1) < 0.001);
  assert.equal(calibrate(messages, 0), 1);
});

test('TokenBudget suit la depense et leve quand le plafond est atteint', () => {
  const budget = new TokenBudget(100);
  assert.equal(budget.bounded, true);
  budget.add({ inputTokens: 60, outputTokens: 10 });
  assert.equal(budget.spent, 70);
  assert.equal(budget.remaining, 30);
  assert.doesNotThrow(() => budget.assert());
  budget.add({ inputTokens: 20, outputTokens: 20 });
  assert.equal(budget.exhausted, true);
  assert.throws(() => budget.assert(), /budget de tokens depasse/);
  assert.match(budget.summary(), /110\/100/);
});

test('un budget non borne ne bloque jamais', () => {
  const budget = new TokenBudget();
  budget.add({ inputTokens: 10_000_000, outputTokens: 0 });
  assert.equal(budget.bounded, false);
  assert.doesNotThrow(() => budget.assert());
});
