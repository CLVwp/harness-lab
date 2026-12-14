/**
 * COUCHE 1 — Provider Ollama, ecrit a la main sur `fetch`.
 *
 * Ce qu'il faut retenir du protocole Ollama :
 *  - POST {base}/api/chat, `stream: true` -> reponse en NDJSON (1 objet JSON par ligne)
 *  - les tool calls arrivent COMPLETS et SANS identifiant (il faut les fabriquer)
 *  - `done: true` sur le dernier objet, avec les compteurs de tokens
 *
 * Aucun SDK : 100 lignes suffisent, et on voit tout.
 */

import { ProviderError, classifyFetchError, classifyHttpError } from '../errors.ts';
import type { ChatRequest, Message, Provider, ProviderEvent, StopReason, ToolSpec } from '../types.ts';

type OllamaMessage = {
  role: 'system' | 'user' | 'assistant' | 'tool';
  content: string;
  thinking?: string;
  tool_calls?: { function: { name: string; arguments: Record<string, unknown> } }[];
  tool_name?: string;
};

type OllamaChunk = {
  message?: { content?: string; thinking?: string; tool_calls?: OllamaMessage['tool_calls'] };
  done?: boolean;
  done_reason?: string;
  prompt_eval_count?: number;
  eval_count?: number;
};

/** Traduit un message interne vers le dialecte Ollama (fonction pure = testable). */
export function toOllamaMessages(messages: Message[]): OllamaMessage[] {
  return messages.map((m): OllamaMessage => {
    if (m.role === 'assistant') {
      const out: OllamaMessage = { role: 'assistant', content: m.content };
      if (m.reasoning) out.thinking = m.reasoning;
      if (m.toolCalls?.length) {
        out.tool_calls = m.toolCalls.map((c) => ({
          function: { name: c.name, arguments: safeParseArgs(c.argsJson) },
        }));
      }
      return out;
    }
    if (m.role === 'tool') {
      return { role: 'tool', content: m.content, tool_name: m.name };
    }
    return { role: m.role, content: m.content };
  });
}

function safeParseArgs(argsJson: string): Record<string, unknown> {
  try {
    const parsed: unknown = JSON.parse(argsJson);
    return parsed && typeof parsed === 'object' ? (parsed as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

function mapDoneReason(reason: string | undefined): StopReason {
  if (reason === 'length') return 'length';
  if (reason === 'stop') return 'stop';
  return 'unknown';
}

export function createOllamaProvider(opts: {
  model?: string;
  baseUrl?: string;
  temperature?: number;
  /** ms sans aucun octet recu avant d'abandonner. */
  idleTimeoutMs?: number;
  /**
   * Modeles "thinking" : false desactive le bloc de reflexion. Sans ca, un
   * modele raisonneur peut consommer tout `num_predict` en reflexion et rendre
   * une reponse vide avec done_reason=length.
   */
  think?: boolean;
  /**
   * Envoyé comme `options.num_ctx` dans chaque requête : la fenetre REELLE
   * allouée par Ollama. Par défaut Ollama sert num_ctx=4096 même si le modèle
   * annonce 256k — sans ça, toute requête au-delà de 4096 échoue. Le harness
   * passe son contextBudget (contexte max envoyé + réserve de sortie).
   */
  numCtx?: number;
}): Provider {
  const baseUrl = (opts.baseUrl ?? 'http://localhost:11434').replace(/\/+$/, '');
  const defaultModel = opts.model ?? 'qwen3.5:9b-q4_K_M';

  return {
    id: 'ollama',
    defaultModel,

    async *chat(req: ChatRequest): AsyncGenerator<ProviderEvent, void, void> {
      const body: Record<string, unknown> = {
        model: req.model || defaultModel,
        messages: toOllamaMessages(req.messages),
        stream: true,
      };
      if (req.tools?.length) body.tools = toTools(req.tools);
      if (opts.think !== undefined) body.think = opts.think;
      const options: Record<string, unknown> = {};
      const temperature = req.temperature ?? opts.temperature;
      if (temperature !== undefined) options.temperature = temperature;
      if (req.maxOutputTokens !== undefined) options.num_predict = req.maxOutputTokens;
      if (opts.numCtx !== undefined) options.num_ctx = opts.numCtx;
      if (Object.keys(options).length > 0) body.options = options;

      const timeout = AbortSignal.timeout(opts.idleTimeoutMs ?? 120_000);
      const signal = req.signal ? AbortSignal.any([req.signal, timeout]) : timeout;

      let res: Response;
      try {
        res = await fetch(`${baseUrl}/api/chat`, {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify(body),
          signal,
        });
      } catch (err) {
        throw classifyFetchError(err, signal);
      }

      if (!res.ok || !res.body) {
        throw classifyHttpError(res.status, await res.text().catch(() => ''));
      }

      // --- Parsing NDJSON : on decoupe sur les sauts de ligne, pas sur les paquets TCP.
      const reader = res.body.getReader();
      const decoder = new TextDecoder();
      let buffer = '';
      let callIndex = 0;
      let sawToolCall = false;
      let stopReason: StopReason = 'stop';

      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });

          let newline = buffer.indexOf('\n');
          while (newline >= 0) {
            const line = buffer.slice(0, newline).trim();
            buffer = buffer.slice(newline + 1);
            newline = buffer.indexOf('\n');
            if (!line) continue;

            let chunk: OllamaChunk;
            try {
              chunk = JSON.parse(line) as OllamaChunk;
            } catch {
              continue; // ligne partielle ou bruit : on ignore
            }

            if (chunk.message?.thinking) {
              yield { type: 'reasoning', delta: chunk.message.thinking };
            }
            if (chunk.message?.content) {
              yield { type: 'text', delta: chunk.message.content };
            }

            // Ollama livre les tool calls d'un bloc : on les rejoue en 3 events
            // pour que l'accumulateur (et donc la boucle) soit identique a OpenAI.
            for (const call of chunk.message?.tool_calls ?? []) {
              sawToolCall = true;
              const index = callIndex++;
              const args = JSON.stringify(call.function.arguments ?? {});
              yield { type: 'tool_call_start', index, id: `ollama_call_${index}`, name: call.function.name };
              yield { type: 'tool_call_delta', index, argsDelta: args };
              yield { type: 'tool_call_end', index };
            }

            if (chunk.done) {
              stopReason = sawToolCall ? 'tool_calls' : mapDoneReason(chunk.done_reason);
              yield {
                type: 'usage',
                usage: {
                  inputTokens: chunk.prompt_eval_count ?? 0,
                  outputTokens: chunk.eval_count ?? 0,
                },
              };
              yield { type: 'done', stopReason };
            }
          }
        }
      } catch (err) {
        throw classifyFetchError(err, signal);
      } finally {
        reader.releaseLock();
      }

      if (sawToolCall) {
        // Ollama n'envoie pas toujours le chunk final quand il y a des tool calls.
        yield { type: 'done', stopReason: 'tool_calls' };
      }
    },
  };
}

function toTools(specs: ToolSpec[]) {
  return specs.map((s) => ({
    type: 'function',
    function: { name: s.name, description: s.description, parameters: s.parameters },
  }));
}

export { ProviderError };
