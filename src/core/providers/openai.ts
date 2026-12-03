/**
 * COUCHE 1 (bis) — Provider "compatible OpenAI" (SSE).
 *
 * C'est le format le plus repandu : OpenAI, Mistral, Groq, vLLM, LM Studio,
 * et meme Ollama via /v1. Ecrire ce provider une fois = porter le harness
 * partout, seul `baseUrl` change.
 *
 * Differences avec Ollama, a bien voir :
 *  - streaming SSE (`data: {...}` + sentinelle `data: [DONE]`), pas du NDJSON
 *  - les tool calls arrivent en DELTAS indexes, et les arguments sont une
 *    CHAINE JSON qui se construit morceau par morceau
 *  - les tool calls ont un vrai `id` (qu'il faut propager dans le message tool)
 */

import { classifyFetchError, classifyHttpError } from '../errors.ts';
import type { ChatRequest, Message, Provider, ProviderEvent, StopReason, ToolSpec } from '../types.ts';

type OpenAIToolCall = {
  index?: number;
  id?: string;
  type?: 'function';
  function?: { name?: string; arguments?: string };
};

type OpenAIChunk = {
  choices?: {
    delta?: { content?: string | null; reasoning_content?: string | null; tool_calls?: OpenAIToolCall[] };
    finish_reason?: string | null;
  }[];
  usage?: { prompt_tokens?: number; completion_tokens?: number } | null;
};

export function toOpenAIMessages(messages: Message[]) {
  return messages.map((m) => {
    if (m.role === 'assistant') {
      const out: Record<string, unknown> = { role: 'assistant', content: m.content };
      if (m.toolCalls?.length) {
        out.tool_calls = m.toolCalls.map((c) => ({
          id: c.id,
          type: 'function',
          function: { name: c.name, arguments: c.argsJson },
        }));
      }
      return out;
    }
    if (m.role === 'tool') {
      // Le lien se fait par `tool_call_id` uniquement : le nom n'interesse pas l'API.
      return { role: 'tool', tool_call_id: m.toolCallId, content: m.content };
    }
    return { role: m.role, content: m.content };
  });
}

function mapFinishReason(reason: string | null | undefined): StopReason {
  if (reason === 'length') return 'length';
  if (reason === 'tool_calls') return 'tool_calls';
  if (reason === 'stop') return 'stop';
  return 'unknown';
}

export function createOpenAIProvider(opts: {
  model?: string;
  baseUrl?: string;
  apiKey?: string;
  temperature?: number;
  headers?: Record<string, string>;
  idleTimeoutMs?: number;
}): Provider {
  const baseUrl = (opts.baseUrl ?? 'https://api.openai.com/v1').replace(/\/+$/, '');
  const defaultModel = opts.model ?? 'gpt-4o-mini';

  return {
    id: 'openai',
    defaultModel,

    async *chat(req: ChatRequest): AsyncGenerator<ProviderEvent, void, void> {
      const body: Record<string, unknown> = {
        model: req.model || defaultModel,
        messages: toOpenAIMessages(req.messages),
        stream: true,
        // Sans ca, l'usage n'est jamais transmis en streaming.
        stream_options: { include_usage: true },
      };
      if (req.tools?.length) {
        body.tools = req.tools.map((s: ToolSpec) => ({
          type: 'function',
          function: { name: s.name, description: s.description, parameters: s.parameters },
        }));
      }
      if (req.temperature !== undefined) body.temperature = req.temperature;
      if (req.maxOutputTokens !== undefined) body.max_tokens = req.maxOutputTokens;

      const timeout = AbortSignal.timeout(opts.idleTimeoutMs ?? 120_000);
      const signal = req.signal ? AbortSignal.any([req.signal, timeout]) : timeout;

      const headers: Record<string, string> = {
        'content-type': 'application/json',
        ...opts.headers,
      };
      if (opts.apiKey) headers.authorization = `Bearer ${opts.apiKey}`;

      let res: Response;
      try {
        res = await fetch(`${baseUrl}/chat/completions`, {
          method: 'POST',
          headers,
          body: JSON.stringify(body),
          signal,
        });
      } catch (err) {
        throw classifyFetchError(err, signal);
      }

      if (!res.ok || !res.body) {
        throw classifyHttpError(res.status, await res.text().catch(() => ''));
      }

      const reader = res.body.getReader();
      const decoder = new TextDecoder();
      let buffer = '';
      let stopReason: StopReason = 'unknown';
      const started = new Set<number>();
      const ids = new Map<number, string>();

      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });

          let sep = buffer.indexOf('\n\n');
          while (sep >= 0) {
            const raw = buffer.slice(0, sep);
            buffer = buffer.slice(sep + 2);
            sep = buffer.indexOf('\n\n');

            for (const line of raw.split('\n')) {
              if (!line.startsWith('data:')) continue;
              const payload = line.slice(5).trim();
              if (!payload) continue;
              if (payload === '[DONE]') {
                yield { type: 'done', stopReason };
                return;
              }

              let chunk: OpenAIChunk;
              try {
                chunk = JSON.parse(payload) as OpenAIChunk;
              } catch {
                continue;
              }

              if (chunk.usage) {
                yield {
                  type: 'usage',
                  usage: {
                    inputTokens: chunk.usage.prompt_tokens ?? 0,
                    outputTokens: chunk.usage.completion_tokens ?? 0,
                  },
                };
              }

              const choice = chunk.choices?.[0];
              if (!choice) continue;

              if (choice.delta?.reasoning_content) {
                yield { type: 'reasoning', delta: choice.delta.reasoning_content };
              }
              if (choice.delta?.content) {
                yield { type: 'text', delta: choice.delta.content };
              }

              for (const [i, tc] of (choice.delta?.tool_calls ?? []).entries()) {
                const index = tc.index ?? i;
                if (!started.has(index)) {
                  started.add(index);
                  const id = tc.id ?? `call_${index}`;
                  ids.set(index, id);
                  yield {
                    type: 'tool_call_start',
                    index,
                    id,
                    name: tc.function?.name ?? 'unknown_tool',
                  };
                } else if (tc.id && !ids.has(index)) {
                  ids.set(index, tc.id);
                }
                if (tc.function?.arguments) {
                  yield { type: 'tool_call_delta', index, argsDelta: tc.function.arguments };
                }
              }

              if (choice.finish_reason) {
                stopReason = mapFinishReason(choice.finish_reason);
                for (const index of started) {
                  yield { type: 'tool_call_end', index };
                  started.delete(index);
                }
              }
            }
          }
        }
      } catch (err) {
        throw classifyFetchError(err, signal);
      } finally {
        reader.releaseLock();
      }

      yield { type: 'done', stopReason };
    },
  };
}
