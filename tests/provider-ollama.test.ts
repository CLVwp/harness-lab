import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createOllamaProvider, toOllamaMessages } from '../src/core/providers/ollama.ts';

/** Stub de fetch : capture le body POSTé et renvoie un flux NDJSON minimal. */
async function withStubbedFetch(
  fn: (bodies: Record<string, unknown>[]) => Promise<void>,
  numCtx?: number,
): Promise<void> {
  const bodies: Record<string, unknown>[] = [];
  const oldFetch = globalThis.fetch;
  globalThis.fetch = (async (_url: unknown, init?: { body?: string }) => {
    bodies.push(JSON.parse(String(init?.body)));
    const line = `${JSON.stringify({
      message: { content: 'ok' },
      done: true,
      done_reason: 'stop',
      prompt_eval_count: 3,
      eval_count: 1,
    })}\n`;
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new TextEncoder().encode(line));
        controller.close();
      },
    });
    return new Response(stream, { status: 200 });
  }) as typeof fetch;
  try {
    const provider = createOllamaProvider({ model: 'm', numCtx });
    for await (const _ev of provider.chat({
      model: 'm',
      messages: [{ role: 'user', content: 'hi' }],
    })) {
      // consomme le flux
    }
  } finally {
    globalThis.fetch = oldFetch;
  }
  await fn(bodies);
}

test('le provider ollama envoie options.num_ctx quand numCtx est réglé', async () => {
  await withStubbedFetch(async (bodies) => {
    assert.equal(bodies.length, 1);
    const options = bodies[0].options as Record<string, unknown>;
    assert.equal(options.num_ctx, 30000);
    assert.equal(bodies[0].stream, true);
  }, 30000);
});

test('sans numCtx, aucune option num_ctx n\'est envoyée', async () => {
  await withStubbedFetch(async (bodies) => {
    const options = (bodies[0].options ?? {}) as Record<string, unknown>;
    assert.equal('num_ctx' in options, false);
  });
});

test('toOllamaMessages traduit tool_calls et thinking', () => {
  const out = toOllamaMessages([
    { role: 'assistant', content: 'a', reasoning: 'r', toolCalls: [{ id: '1', name: 'bash', argsJson: '{"command":"ls"}' }] },
    { role: 'tool', toolCallId: '1', name: 'bash', content: 'ok' },
  ]);
  assert.equal(out[0].thinking, 'r');
  assert.deepEqual(out[0].tool_calls?.[0].function, { name: 'bash', arguments: { command: 'ls' } });
  assert.deepEqual(out[1], { role: 'tool', content: 'ok', tool_name: 'bash' });
});
