/**
 * DEMO 7 — Robustesse : retry, backoff, et la limite qu'on ne peut pas ignorer.
 *
 * Scenario A : le provider echoue AVANT le premier evenement (429, 503, DNS).
 *              -> on reessaie, avec un delai aleatoire croissant.
 * Scenario B : le provider echoue APRES avoir emis du texte.
 *              -> on ne reessaie PAS : le client aurait un texte en double.
 *
 *   node demos/07-retry.ts
 */

import { ProviderError } from '../src/core/errors.ts';
import { backoffDelay, streamWithRetry, withRetry } from '../src/harness/retry.ts';
import type { ProviderEvent } from '../src/core/types.ts';

console.log('--- distribution du backoff (full jitter) ---');
for (let attempt = 1; attempt <= 5; attempt += 1) {
  const samples = Array.from({ length: 6 }, () => backoffDelay(attempt, 500, 8000));
  console.log(`tentative ${attempt} (plafond ${Math.min(8000, 500 * 2 ** (attempt - 1))} ms): ${samples.join(', ')}`);
}

console.log('\n--- scenario A : echec avant tout evenement ---');
let calls = 0;
async function* flaky(): AsyncGenerator<ProviderEvent, void, void> {
  calls += 1;
  if (calls < 3) {
    throw new ProviderError('rate limit simule', { kind: 'rate_limit', status: 429 });
  }
  yield { type: 'text', delta: 'reponse obtenue au 3e essai' };
  yield { type: 'done', stopReason: 'stop' };
}

let received = '';
for await (const event of streamWithRetry(flaky, {
  attempts: 4,
  baseDelayMs: 120,
  onRetry: ({ attempt, delayMs, error }) =>
    console.log(`  retry ${attempt}: ${(error as ProviderError).kind} dans ${delayMs} ms`),
})) {
  if (event.type === 'text') received += event.delta;
}
console.log(`  resultat: "${received}" apres ${calls} appel(s)`);

console.log('\n--- scenario B : echec APRES emission ---');
let callsB = 0;
async function* breaksMidStream(): AsyncGenerator<ProviderEvent, void, void> {
  callsB += 1;
  yield { type: 'text', delta: 'debut de reponse... ' };
  throw new ProviderError('connexion coupee', { kind: 'network' });
}

try {
  for await (const event of streamWithRetry(breaksMidStream, {
    attempts: 4,
    baseDelayMs: 50,
    onRetry: ({ attempt }) => console.log(`  retry ${attempt} (ne devrait pas arriver)`),
  })) {
    if (event.type === 'text') process.stdout.write(`  recu: ${event.delta}`);
  }
} catch (err) {
  console.log(`  abandon immediat: ${(err as ProviderError).kind} (${callsB} appel, pas de doublon)`);
}

console.log('\n--- classification : ce qui est retentable ou non ---');
const cases: [string, ProviderError][] = [
  ['429', new ProviderError('x', { kind: 'rate_limit', status: 429 })],
  ['401', new ProviderError('x', { kind: 'auth', status: 401 })],
  ['contexte trop long', new ProviderError('x', { kind: 'context_overflow' })],
  ['503', new ProviderError('x', { kind: 'server', status: 503 })],
];
for (const [label, err] of cases) {
  console.log(`  ${label.padEnd(20)} retryable=${err.retryable}`);
}

console.log('\n--- withRetry sur une fonction classique ---');
let n = 0;
const value = await withRetry(
  async () => {
    n += 1;
    if (n < 2) throw new ProviderError('503 simule', { kind: 'server', status: 503 });
    return 'ok';
  },
  { attempts: 3, baseDelayMs: 30, onRetry: ({ attempt, delayMs }) => console.log(`  retry ${attempt} dans ${delayMs} ms`) },
);
console.log(`  valeur: ${value} (${n} tentative(s))`);
