/**
 * Provider "mock" — indispensable pour apprendre (et pour tester).
 *
 * Il joue un scenario scripte sans reseau ni modele : on peut donc observer
 * la boucle, la troncature de contexte, les retries ou les permissions de
 * facon deterministe. C'est aussi ce qui rend les tests possibles.
 */

import { ProviderError } from '../errors.ts';
import type { ChatRequest, Provider, ProviderEvent, Usage } from '../types.ts';

export type MockTurn =
  | { kind: 'text'; text: string; reasoning?: string; usage?: Partial<Usage> }
  | { kind: 'tools'; calls: { name: string; args?: unknown }[]; text?: string; usage?: Partial<Usage> }
  | { kind: 'error'; error: ProviderError['kind']; message?: string; status?: number };

/** Decoupe un texte en petits morceaux pour simuler un vrai flux de tokens. */
function chunk(text: string, size = 12): string[] {
  const out: string[] = [];
  for (let i = 0; i < text.length; i += size) out.push(text.slice(i, i + size));
  return out;
}

export function createMockProvider(
  turns: MockTurn[],
  opts: { model?: string; delayMs?: number } = {},
): Provider & { calls: ChatRequest[]; remaining: () => number } {
  let cursor = 0;
  const calls: ChatRequest[] = [];
  const delay = opts.delayMs ?? 0;

  async function* play(turn: MockTurn, signal?: AbortSignal): AsyncGenerator<ProviderEvent, void, void> {
    if (turn.kind === 'error') {
      throw new ProviderError(turn.message ?? `erreur simulee (${turn.error})`, {
        kind: turn.error,
        status: turn.status,
      });
    }

    const checkpoint = () => {
      if (signal?.aborted) throw new ProviderError('annule par le client', { kind: 'aborted', retryable: false });
    };

    const text = turn.kind === 'text' ? turn.text : (turn.text ?? '');
    const reasoning = turn.kind === 'text' ? turn.reasoning : undefined;

    for (const piece of chunk(reasoning ?? '')) {
      if (delay) await sleep(delay);
      checkpoint();
      yield { type: 'reasoning', delta: piece };
    }
    for (const piece of chunk(text)) {
      if (delay) await sleep(delay);
      checkpoint();
      yield { type: 'text', delta: piece };
    }

    if (turn.kind === 'tools') {
      for (const [index, call] of turn.calls.entries()) {
        yield { type: 'tool_call_start', index, id: `mock_${cursor}_${index}`, name: call.name };
        // Arguments livres en plusieurs deltas, comme un vrai modele.
        const json = JSON.stringify(call.args ?? {});
        for (const piece of chunk(json, 7)) {
          if (delay) await sleep(delay);
          checkpoint();
          yield { type: 'tool_call_delta', index, argsDelta: piece };
        }
        yield { type: 'tool_call_end', index };
      }
    }

    const usage: Usage = {
      inputTokens: turn.usage?.inputTokens ?? 0,
      outputTokens: turn.usage?.outputTokens ?? 0,
    };
    yield { type: 'usage', usage };
    yield { type: 'done', stopReason: turn.kind === 'tools' ? 'tool_calls' : 'stop' };
  }

  return {
    id: 'mock',
    defaultModel: opts.model ?? 'mock-1',
    calls,
    remaining: () => Math.max(0, turns.length - cursor),
    async *chat(req: ChatRequest): AsyncGenerator<ProviderEvent, void, void> {
      calls.push(structuredClone(req));
      const turn = turns[cursor] ?? { kind: 'text', text: '(scenario termine)' };
      cursor += 1;
      yield* play(turn, req.signal);
    },
  };
}

function sleep(ms: number) {
  return new Promise<void>((resolve) => setTimeout(resolve, ms));
}
