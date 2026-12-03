/**
 * COUCHE 10 — Le REPL.
 *
 * Trois details qui font la difference a l'usage :
 *  - Ctrl+C pendant une generation INTERROMPT l'agent (AbortSignal) sans tuer
 *    le processus : on garde sa session et son contexte.
 *  - Les approbations de permissions passent par la MEME file de lignes, sinon
 *    deux lecteurs se disputent stdin (et on perd des entrees en mode pipe).
 *  - On lit des lignes, pas `rl.question` : sur une entree non-TTY, `question`
 *    laisse les lignes suivantes sans listener et elles disparaissent.
 */

import { createInterface } from 'node:readline/promises';
import type { Agent } from '../harness/agent.ts';
import type { Approver, ApprovalRequest } from '../harness/permissions.ts';
import { estimateConversationTokens } from '../harness/tokens.ts';
import { dispatchCommand, type CommandContext } from './commands.ts';
import type { Renderer } from './render.ts';

/** Permet de connecter l'approbateur de permissions au REPL apres sa creation. */
export type ApprovalBridge = {
  handler: Approver | undefined;
  approve: Approver;
};

export function createApprovalBridge(): ApprovalBridge {
  const bridge: ApprovalBridge = {
    handler: undefined,
    approve: async (req: ApprovalRequest) => {
      if (!bridge.handler) return false;
      return bridge.handler(req);
    },
  };
  return bridge;
}

export type ReplOptions = {
  agent: Agent;
  renderer: Renderer;
  commandCtx: Omit<CommandContext, 'agent'>;
  approvalBridge: ApprovalBridge;
  initialPrompt?: string;
  /** Affiche une banniere (session reprise, provider...). */
  banner?: string;
};

export async function startRepl(opts: ReplOptions): Promise<void> {
  const { agent, renderer, approvalBridge } = opts;
  const rl = createInterface({
    input: process.stdin,
    output: process.stdout,
    terminal: process.stdin.isTTY === true,
  });
  const ctx: CommandContext = { ...opts.commandCtx, agent };

  // --- File de lignes unique, partagee par la boucle principale et l'approbateur.
  const queue: string[] = [];
  const waiters: ((line: string | null) => void)[] = [];
  let closed = false;

  rl.on('line', (line) => {
    const waiter = waiters.shift();
    if (waiter) waiter(line);
    else queue.push(line);
  });
  rl.on('close', () => {
    closed = true;
    while (waiters.length > 0) waiters.shift()!(null);
  });

  const nextLine = (): Promise<string | null> => {
    if (queue.length > 0) return Promise.resolve(queue.shift()!);
    if (closed) return Promise.resolve(null);
    return new Promise((resolve) => waiters.push(resolve));
  };

  let current: AbortController | null = null;

  rl.on('SIGINT', () => {
    if (current) {
      current.abort();
      current = null;
      process.stdout.write('\n');
      renderer.handle({ type: 'notice', level: 'warn', text: 'generation interrompue' });
      return;
    }
    closed = true;
    rl.close();
  });

  approvalBridge.handler = async (req: ApprovalRequest): Promise<boolean> => {
    renderer.flushLine();
    const detail = req.danger ? ` [${req.danger}]` : '';
    process.stdout.write(`  autoriser ${req.tool}${detail} ? (o/N) `);
    const line = await nextLine();
    return line !== null && /^o(ui)?$/i.test(line.trim());
  };

  if (opts.banner) process.stdout.write(opts.banner);
  process.stdout.write('Tape /help pour les commandes, Ctrl+C pour interrompre.\n');

  const run = async (input: string) => {
    current = new AbortController();
    try {
      for await (const event of agent.send(input, { signal: current.signal })) {
        renderer.handle(event);
        if (event.type === 'done' && event.stopReason !== 'completed') {
          renderer.handle({ type: 'notice', level: 'info', text: `arret: ${event.stopReason}` });
        }
      }
    } catch (err) {
      renderer.handle({ type: 'notice', level: 'error', text: (err as Error).message });
    } finally {
      current = null;
    }
  };

  if (opts.initialPrompt?.trim()) {
    await run(opts.initialPrompt.trim());
  }

  // Quatre infos qu'on veut toujours sous les yeux : qui repond, quelle taille
  // de contexte il reste, et ce que l'agent a le droit de faire.
  // ponytail: le mode ne se change qu'avec /mode ; un cycle au clavier
  // (Shift+Tab, comme dans Claude Code) demanderait de gerer les keypress de
  // readline a la place des lignes.
  const statusLine = () => {
    const used = estimateConversationTokens(agent.messages);
    return `[${ctx.provider}/${ctx.model} \u00b7 ~${used}/${ctx.contextBudget} tok \u00b7 ${ctx.policy.mode}]`;
  };

  while (!closed) {
    process.stdout.write(`\n${statusLine()} \u203A `);
    const line = await nextLine();
    if (line === null) break;

    const input = line.trim();
    if (!input) continue;

    if (input.startsWith('/')) {
      const result = await dispatchCommand(input, ctx);
      if (!result) {
        renderer.handle({ type: 'notice', level: 'warn', text: `commande inconnue: ${input.split(/\s+/)[0]}` });
        continue;
      }
      if (result.render) process.stdout.write(`${result.render}\n`);
      if (result.exit) break;
      continue;
    }

    await run(input);
  }

  rl.close();
}

export { type CommandContext };
