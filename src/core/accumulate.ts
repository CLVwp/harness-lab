/**
 * COUCHE 2 (suite) — Reassemblage du flux.
 *
 * Le provider emet des tool calls en morceaux ; le harness a besoin d'un tour
 * complet (texte + liste d'appels). L'accumulateur fait le pont, et il est
 * trivial a tester parce qu'il ne connait ni HTTP ni le disque.
 */

import type { ProviderEvent, StopReason, ToolCall, Usage } from './types.ts';

export type AccumulatedTurn = {
  content: string;
  reasoning: string;
  toolCalls: ToolCall[];
  usage: Usage;
  stopReason: StopReason;
};

export type Accumulator = {
  push(event: ProviderEvent): void;
  result(): AccumulatedTurn;
};

export function createAccumulator(): Accumulator {
  let content = '';
  let reasoning = '';
  let stopReason: StopReason = 'stop';
  let usage: Usage = { inputTokens: 0, outputTokens: 0 };
  const calls = new Map<number, { id: string; name: string; args: string }>();

  return {
    push(event) {
      switch (event.type) {
        case 'text':
          content += event.delta;
          break;
        case 'reasoning':
          reasoning += event.delta;
          break;
        case 'tool_call_start':
          calls.set(event.index, { id: event.id, name: event.name, args: '' });
          break;
        case 'tool_call_delta': {
          const call = calls.get(event.index);
          if (call) call.args += event.argsDelta;
          break;
        }
        case 'tool_call_end':
          break;
        case 'usage':
          usage = event.usage;
          break;
        case 'done':
          stopReason = event.stopReason;
          break;
      }
    },
    result() {
      const toolCalls: ToolCall[] = [...calls.entries()]
        .sort((a, b) => a[0] - b[0])
        .map(([index, c]) => ({
          id: c.id || `call_${index}`,
          name: c.name,
          argsJson: c.args.trim() || '{}',
        }));
      return {
        content,
        reasoning,
        toolCalls,
        usage,
        stopReason: toolCalls.length > 0 ? 'tool_calls' : stopReason,
      };
    },
  };
}
