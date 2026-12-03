import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ProviderError, classifyFetchError, classifyHttpError } from '../src/core/errors.ts';
import { backoffDelay, streamWithRetry, withRetry } from '../src/harness/retry.ts';
import type { ProviderEvent } from '../src/core/types.ts';

test('classification HTTP : 429 et 5xx retentables, 401 et 400 non', () => {
  assert.equal(classifyHttpError(429, 'slow down').retryable, true);
  assert.equal(classifyHttpError(503, 'unavailable').retryable, true);
  assert.equal(classifyHttpError(401, 'no').kind, 'auth');
  assert.equal(classifyHttpError(401, 'no').retryable, false);
  assert.equal(classifyHttpError(400, 'bad').retryable, false);
});

test('un corps mentionnant la fenetre de contexte est classe context_overflow', () => {
  const err = classifyHttpError(400, 'This model maximum context length is 8192 tokens');
  assert.equal(err.kind, 'context_overflow');
  assert.equal(err.retryable, false);
});

test('les erreurs fetch sont normalisees', () => {
  const err = classifyFetchError(new TypeError('fetch failed'));
  assert.equal(err.kind, 'network');
  assert.equal(err.retryable, true);
  const aborted = new AbortController();
  aborted.abort();
  assert.equal(classifyFetchError(new Error('x'), aborted.signal).kind, 'aborted');
});

test('backoffDelay reste sous le plafond et croit avec les tentatives', () => {
  const values = Array.from({ length: 200 }, (_, i) => backoffDelay((i % 5) + 1, 100, 2000));
  assert.ok(values.every((v) => v >= 0 && v <= 2000));
  const maxAttempt1 = Math.max(...Array.from({ length: 200 }, () => backoffDelay(1, 100, 2000)));
  const maxAttempt4 = Math.max(...Array.from({ length: 200 }, () => backoffDelay(4, 100, 2000)));
  assert.ok(maxAttempt4 > maxAttempt1);
});

test('withRetry reessaie le retentable puis reussit', async () => {
  let calls = 0;
  const value = await withRetry(
    async () => {
      calls += 1;
      if (calls < 3) throw new ProviderError('503', { kind: 'server', status: 503 });
      return 'ok';
    },
    { attempts: 5, baseDelayMs: 1 },
  );
  assert.equal(value, 'ok');
  assert.equal(calls, 3);
});

test('withRetry ne reessaie pas une erreur non retentable', async () => {
  let calls = 0;
  await assert.rejects(
    withRetry(
      async () => {
        calls += 1;
        throw new ProviderError('401', { kind: 'auth', status: 401 });
      },
      { attempts: 5, baseDelayMs: 1 },
    ),
  );
  assert.equal(calls, 1);
});

test('withRetry abandonne apres le nombre de tentatives', async () => {
  let calls = 0;
  await assert.rejects(
    withRetry(
      async () => {
        calls += 1;
        throw new ProviderError('503', { kind: 'server', status: 503 });
      },
      { attempts: 3, baseDelayMs: 1 },
    ),
  );
  assert.equal(calls, 3);
});

async function* okStream(): AsyncGenerator<ProviderEvent, void, void> {
  yield { type: 'text', delta: 'a' };
  yield { type: 'done', stopReason: 'stop' };
}

test('streamWithRetry reessaie un echec avant le premier evenement', async () => {
  let calls = 0;
  async function* flaky(): AsyncGenerator<ProviderEvent, void, void> {
    calls += 1;
    if (calls < 2) throw new ProviderError('429', { kind: 'rate_limit', status: 429 });
    yield* okStream();
  }
  const events: string[] = [];
  for await (const event of streamWithRetry(flaky, { attempts: 3, baseDelayMs: 1 })) events.push(event.type);
  assert.deepEqual(events, ['text', 'done']);
  assert.equal(calls, 2);
});

test('streamWithRetry ne rejoue jamais un flux deja commence', async () => {
  let calls = 0;
  async function* breaks(): AsyncGenerator<ProviderEvent, void, void> {
    calls += 1;
    yield { type: 'text', delta: 'debut' };
    throw new ProviderError('coupure', { kind: 'network' });
  }
  await assert.rejects(async () => {
    for await (const _event of streamWithRetry(breaks, { attempts: 3, baseDelayMs: 1 })) {
      // on consomme
    }
  }, /coupure/);
  assert.equal(calls, 1);
});
