/**
 * COUCHE 5 — La boucle. C'est le coeur du harness : ~150 lignes qui font
 * la difference entre "un appel API" et "un agent".
 *
 * Invariants (les memes dans tous les harness serieux) :
 *  1. Chaque appel d'outil recoit TOUJOURS une reponse `tool`, meme en erreur.
 *     Un appel sans reponse casse la conversation au tour suivant.
 *  2. La boucle est bornee (maxSteps) et le budget verifie avant chaque appel.
 *  3. Le contexte est ajuste AVANT l'appel, jamais pendant.
 *  4. Une erreur d'outil n'arrete pas l'agent : elle devient un message.
 */

import { createAccumulator } from '../core/accumulate.ts';
import { ProviderError } from '../core/errors.ts';
import type { Message, Provider, ToolCall, Usage } from '../core/types.ts';
import { parseToolArgs } from './args.ts';
import { TokenBudget } from './budget.ts';
import { compactHistory } from './compaction.ts';
import { fitContext } from './context.ts';
import type { IoGuard } from './io.ts';
import { authorize, type Approver, type PermissionPolicy, createPolicy } from './permissions.ts';
import { streamWithRetry } from './retry.ts';
import type { SessionStore } from './session.ts';
import { estimateConversationTokens } from './tokens.ts';
import type { Tool, ToolResult } from './tools/types.ts';
import { truncate } from './tools/types.ts';
import { validateArgs, type JsonSchema } from './validate.ts';

export type AgentStopReason = 'completed' | 'max_steps' | 'budget' | 'aborted' | 'error';

export type AgentEvent =
  | { type: 'turn_start'; step: number }
  | { type: 'text'; delta: string }
  | { type: 'reasoning'; delta: string }
  | { type: 'tool_request'; call: ToolCall; args: Record<string, unknown> | null }
  | { type: 'tool_result'; id: string; name: string; ok: boolean; preview: string; ms: number; /** Sortie complete (tronquee a maxOutputChars) : sert aux blocs pliables de la TUI. */ content: string }
  | { type: 'notice'; level: 'info' | 'warn' | 'error'; text: string }
  | {
      type: 'context';
      beforeTokens: number;
      afterTokens: number;
      droppedSegments: number;
      truncatedToolResults: number;
      hardTruncatedMessages: number;
    }
  | { type: 'usage'; usage: Usage; budget: string }
  | { type: 'done'; stopReason: AgentStopReason; steps: number; text: string };

export type AgentOptions = {
  provider: Provider;
  model: string;
  tools: Tool[];
  systemPrompt: string;
  cwd: string;
  /** Historique deja existant (reprise de session). */
  history?: Message[];
  maxSteps?: number;
  contextBudget?: number;
  reserveOutput?: number;
  /** Budget total en tokens sur la session (defaut : illimite). */
  tokenBudget?: number;
  maxOutputTokens?: number;
  temperature?: number;
  policy?: PermissionPolicy;
  approve?: Approver;
  nonInteractive?: boolean;
  session?: SessionStore;
  /** Compteur d'écritures disque : startTurn/endTurn encadrent chaque send. */
  io?: IoGuard;
  /** Ou ecrire les diagnostics (retry...). Defaut : stderr, la TUI passe son transcript. */
  log?: (text: string) => void;
  toolTimeoutMs?: number;
  maxOutputChars?: number;
};

export type Agent = {
  readonly messages: Message[];
  readonly budget: TokenBudget;
  send(userText: string, opts?: { signal?: AbortSignal }): AsyncGenerator<AgentEvent, void, void>;
  compact(): Promise<{ before: number; after: number; summarizedSegments: number } | null>;
  /** Remplace la session persistée à chaud (commande /resume). */
  setSession(session?: SessionStore): void;
};

const RESULT_PREVIEW = 240;

export function createAgent(opts: AgentOptions): Agent {
  const messages: Message[] = [{ role: 'system', content: opts.systemPrompt }, ...(opts.history ?? [])];
  const budget = new TokenBudget(opts.tokenBudget);
  const policy = opts.policy ?? createPolicy('default');
  const maxSteps = Math.max(1, opts.maxSteps ?? 20);
  const toolTimeoutMs = opts.toolTimeoutMs ?? 120_000;
  const maxOutputChars = opts.maxOutputChars ?? 30_000;
  const log = opts.log ?? ((text: string) => process.stderr.write(text));
  const contextBudget = Math.max(1000, opts.contextBudget ?? 30_000);
  const reserveOutput = Math.max(256, opts.reserveOutput ?? 2_000);
  let lastText = '';
  let stepText = '';

  async function persist(message: Message): Promise<void> {
    messages.push(message);
    if (opts.session && message.role !== 'system') await opts.session.appendMessage(message);
  }

  async function* send(userText: string, runOpts: { signal?: AbortSignal } = {}): AsyncGenerator<AgentEvent, void, void> {
    opts.io?.startTurn();
    try {
      yield* run(userText, runOpts);
    } finally {
      // Dernier filet : quoi qu'il arrive (done, erreur, abandon), le buffer de
      // session part en UN seul appendFile et le tour I/O est comptabilisé.
      await opts.session?.flush();
      const turn = opts.io?.endTurn();
      if (turn && (turn.exceeded || opts.io!.overWarnThreshold())) {
        const mo = (turn.bytes / 1048576).toFixed(1);
        log(
          `\n[io] tour: ${turn.writes} écriture(s), ${mo} Mo` +
            (turn.exceeded ? ` — plafond ${opts.io!.opts.maxWriteMbPerTurn} Mo/tour dépassé` : '') +
            (opts.io!.overWarnThreshold() ? ` — session au-dessus du seuil d'alerte (${opts.io!.opts.warnMb} Mo)` : '') +
            '\n',
        );
      }
    }
  }

  async function* run(userText: string, runOpts: { signal?: AbortSignal } = {}): AsyncGenerator<AgentEvent, void, void> {
    const signal = runOpts.signal;
    lastText = '';
    await persist({ role: 'user', content: userText });

    for (let step = 1; step <= maxSteps; step += 1) {
      if (signal?.aborted) {
        yield { type: 'done', stopReason: 'aborted', steps: step - 1, text: lastText };
        return;
      }

      // (3) Ajuster le contexte AVANT l'appel.
      const plan = fitContext(messages, {
        budget: contextBudget - reserveOutput,
        keepRecentSegments: 2,
      });
      if (plan.changed) {
        messages.length = 0;
        messages.push(...plan.messages);
        yield {
          type: 'context',
          beforeTokens: plan.beforeTokens,
          afterTokens: plan.afterTokens,
          droppedSegments: plan.droppedSegments,
          truncatedToolResults: plan.truncatedToolResults,
          hardTruncatedMessages: plan.hardTruncatedMessages,
        };
      }
      if (plan.overBudget) {
        yield {
          type: 'notice',
          level: 'warn',
          text: `contexte encore au-dessus du budget (${plan.afterTokens} > ${contextBudget - reserveOutput}). Utiliser /compact.`,
        };
      }

      // Budget dur.
      try {
        budget.assert();
      } catch (err) {
        yield { type: 'notice', level: 'warn', text: (err as Error).message };
        yield { type: 'done', stopReason: 'budget', steps: step - 1, text: lastText };
        return;
      }

      yield { type: 'turn_start', step };

      // --- Appel provider, avec retry uniquement avant le premier evenement.
      const accumulator = createAccumulator();
      try {
        const stream = streamWithRetry(
          () =>
            opts.provider.chat({
              model: opts.model,
              messages,
              tools: opts.tools.map((t) => ({ name: t.name, description: t.description, parameters: t.parameters })),
              temperature: opts.temperature,
              maxOutputTokens: opts.maxOutputTokens,
              signal,
            }),
          {
            attempts: 3,
            signal,
            onRetry: ({ attempt, delayMs, error }) => {
              const detail = error instanceof ProviderError ? error.kind : String(error);
              log(`\n[retry ${attempt}] ${detail}, nouvelle tentative dans ${delayMs} ms\n`);
            },
          },
        );

        stepText = '';
        for await (const event of stream) {
          accumulator.push(event);
          if (event.type === 'text') {
            stepText += event.delta;
            yield { type: 'text', delta: event.delta };
          } else if (event.type === 'reasoning') {
            yield { type: 'reasoning', delta: event.delta };
          }
        }
      } catch (err) {
        if (signal?.aborted) {
          yield { type: 'done', stopReason: 'aborted', steps: step, text: lastText };
          return;
        }
        const text = err instanceof ProviderError ? `${err.kind}: ${err.message}` : String(err);
        yield { type: 'notice', level: 'error', text };
        yield { type: 'done', stopReason: 'error', steps: step, text: lastText };
        return;
      }

      // On garde comme "reponse finale" le dernier tour qui a reellement
      // produit du texte, pas la narration collee aux appels d'outils.
      if (stepText.trim()) lastText = stepText;
      const turn = accumulator.result();

      // (1) On enregistre l'assistant AVANT d'executer les outils, sinon la
      // conversation est incoherente si un outil plante.
      await persist({
        role: 'assistant',
        content: turn.content,
        ...(turn.reasoning ? { reasoning: turn.reasoning } : {}),
        ...(turn.toolCalls.length > 0 ? { toolCalls: turn.toolCalls } : {}),
      });

      budget.add(turn.usage);
      if (opts.session) await opts.session.recordUsage(turn.usage);
      yield { type: 'usage', usage: turn.usage, budget: budget.summary() };

      if (turn.toolCalls.length === 0) {
        if (turn.stopReason === 'length') {
          yield { type: 'notice', level: 'warn', text: 'reponse coupee par la limite de tokens (stopReason=length)' };
        }
        yield { type: 'done', stopReason: 'completed', steps: step, text: turn.content };
        return;
      }

      // --- Execution des outils, sequentielle (ordre = dependances).
      for (const call of turn.toolCalls) {
        const started = Date.now();
        const parsedArgs = parseToolArgs(call.argsJson);
        yield { type: 'tool_request', call, args: parsedArgs.ok ? parsedArgs.value : null };
        const { message, preview, ok, content } = await executeToolCall(
          call,
          { ...opts, policy, maxOutputChars },
          {
            cwd: opts.cwd,
            signal,
            maxOutputChars,
            io: opts.io,
            // Le log bash part dans la session (bufferisée) : recordBash est
            // synchrone, le flush est fait en fin de step.
            onBash: opts.session ? (rec) => opts.session!.recordBash(rec) : undefined,
          },
          toolTimeoutMs,
        );
        await persist(message);
        yield { type: 'tool_result', id: call.id, name: call.name, ok, preview, ms: Date.now() - started, content };
      }
      // Un appendFile par step (pas par message) : compromis crash-safe / usure SSD.
      await opts.session?.flush();
    }

    yield { type: 'done', stopReason: 'max_steps', steps: maxSteps, text: lastText };
  }

  return {
    messages,
    budget,
    send,
    setSession(session) {
      opts.session = session;
    },
    async compact() {
      const before = estimateConversationTokens(messages);
      const result = await compactHistory({
        provider: opts.provider,
        model: opts.model,
        messages,
        keepRecentSegments: 2,
      });
      if (result.summarizedSegments === 0) return null;
      messages.length = 0;
      messages.push(...result.messages);
      budget.add(result.usage);
      if (opts.session) await opts.session.rewrite(messages);
      return {
        before,
        after: estimateConversationTokens(messages),
        summarizedSegments: result.summarizedSegments,
      };
    },
  };
}

type ExecuteDeps = AgentOptions & { policy: PermissionPolicy; maxOutputChars: number };
type ToolCtx = {
  cwd: string;
  signal?: AbortSignal;
  maxOutputChars: number;
  io?: IoGuard;
  onBash?: (rec: { cmd: string; code: number | null; ms: number; outBytes: number; timedOut: boolean }) => void;
};

/** Un appel d'outil ne doit JAMAIS lever : il produit un message `tool`. */
async function executeToolCall(
  call: ToolCall,
  deps: ExecuteDeps,
  ctx: ToolCtx,
  timeoutMs: number,
): Promise<{ message: Extract<Message, { role: 'tool' }>; preview: string; ok: boolean; content: string }> {
  const fail = (content: string) => ({
    message: { role: 'tool' as const, toolCallId: call.id, name: call.name, content, isError: true },
    preview: content,
    ok: false,
    content,
  });

  const tool = deps.tools.find((t) => t.name === call.name);
  if (!tool) {
    const known = deps.tools.map((t) => t.name).join(', ');
    return fail(`outil inconnu: "${call.name}". Outils disponibles: ${known}`);
  }

  const parsed = parseToolArgs(call.argsJson);
  if (!parsed.ok) return fail(parsed.error);

  const schema = { ...(tool.parameters as JsonSchema), type: 'object' as const };
  const errors = validateArgs(schema, parsed.value);
  if (errors.length > 0) return fail(`arguments invalides pour ${call.name}: ${errors.join('; ')}`);

  const decision = await authorize({
    policy: deps.policy,
    tool: call.name,
    args: parsed.value,
    approve: deps.approve,
    nonInteractive: deps.nonInteractive,
  });
  if (!decision.allowed) {
    return fail(`appel refuse (${decision.reason ?? 'politique de permissions'}). Ne pas reessayer a l'identique.`);
  }

  let result: ToolResult;
  try {
    result = await withTimeout(tool.run(parsed.value, ctx), timeoutMs, tool.name);
  } catch (err) {
    return fail(`l'outil ${call.name} a echoue: ${(err as Error).message}`);
  }

  const content = truncate(result.content, ctx.maxOutputChars);
  return {
    message: {
      role: 'tool',
      toolCallId: call.id,
      name: call.name,
      content,
      ...(result.isError ? { isError: true } : {}),
    },
    preview: truncate(content.replace(/\s+/g, ' ').trim(), RESULT_PREVIEW),
    ok: !result.isError,
    content,
  };
}

function withTimeout<T>(promise: Promise<T>, ms: number, label: string): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`timeout apres ${ms} ms`)), ms);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (err: unknown) => {
        clearTimeout(timer);
        reject(err instanceof Error ? err : new Error(String(err)));
      },
    );
  }).catch((err: unknown) => {
    throw new Error(`${label}: ${err instanceof Error ? err.message : String(err)}`);
  });
}
