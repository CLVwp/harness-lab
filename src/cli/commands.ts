/**
 * COUCHE 10 — Slash commands.
 *
 * Un harness utilisable expose ses leviers : etat du contexte, cout, session,
 * compaction, outils. Sans ca, l'utilisateur subit au lieu de piloter.
 */

import type { Agent } from '../harness/agent.ts';
import { splitSegments } from '../harness/context.ts';
import { estimateConversationTokens } from '../harness/tokens.ts';
import type { Tool } from '../harness/tools/types.ts';
import { SessionStore } from '../harness/session.ts';

export type CommandContext = {
  agent: Agent;
  tools: Tool[];
  session?: SessionStore;
  provider: string;
  model: string;
  contextBudget: number;
  cwd: string;
  sessionDir: string;
  policy: 'default' | 'read-only' | 'yolo';
};

export type CommandResult = { exit?: boolean; output?: string; render?: string };

type Handler = {
  description: string;
  run: (arg: string, ctx: CommandContext) => CommandResult | Promise<CommandResult>;
};

export const COMMANDS: Record<string, Handler> = {
  '/help': {
    description: 'liste les commandes disponibles',
    run: () =>
      ({
        render: [
          'Commandes:',
          ...Object.entries(COMMANDS).map(([name, h]) => `  ${name.padEnd(10)} ${h.description}`),
          '',
          'Raccourcis: Entree = envoyer, Ctrl+C = interrompre la generation (2x = quitter).',
        ].join('\n'),
      }) as CommandResult,
  },

  '/tools': {
    description: 'liste les outils et leurs permissions effectives',
    run: (_arg, ctx) =>
      ({
        render: ctx.tools
          .map((t) => `  ${t.name.padEnd(12)} ${t.readOnly ? 'lecture' : 'ecriture'}  ${t.description.slice(0, 70)}`)
          .join('\n'),
      }) as CommandResult,
  },

  '/context': {
    description: 'etat du contexte et du budget',
    run: (_arg, ctx) => {
      const tokens = estimateConversationTokens(ctx.agent.messages);
      return {
        render: [
          `messages      : ${ctx.agent.messages.length}`,
          `contexte      : ~${tokens} tokens (budget ${ctx.contextBudget})`,
          `budget session: ${ctx.agent.budget.summary()}`,
          `provider      : ${ctx.provider} / ${ctx.model}`,
          `permissions   : ${ctx.policy}`,
          `session       : ${ctx.session ? ctx.session.id : '(non persistee)'}`,
        ].join('\n'),
      };
    },
  },

  '/compact': {
    description: 'resume les vieux tours via le modele (libere du contexte)',
    run: async (_arg, ctx) => {
      const result = await ctx.agent.compact();
      if (!result) {
        const segments = splitSegments(ctx.agent.messages).segments.length;
        return {
          render:
            `rien a compacter : ${segments} segment(s) seulement, et la compaction ` +
            'garde les 2 derniers tours bruts (il en faut donc 3+).',
        };
      }
      return {
        render: `compaction: ${result.before} -> ${result.after} tokens (${result.summarizedSegments} segment(s) resumes)`,
      };
    },
  },

  '/clear': {
    description: 'vide la conversation (garde le prompt systeme)',
    run: async (_arg, ctx) => {
      const system = ctx.agent.messages.filter((m) => m.role === 'system');
      ctx.agent.messages.length = 0;
      ctx.agent.messages.push(...system);
      if (ctx.session) await ctx.session.rewrite(ctx.agent.messages);
      return { render: 'conversation videe' };
    },
  },

  '/sessions': {
    description: 'liste les sessions enregistrees (reprise: --resume <id>)',
    run: async (_arg, ctx) => {
      const metas = await SessionStore.list(ctx.sessionDir);
      if (metas.length === 0) return { render: 'aucune session enregistree' };
      return {
        render: metas
          .map((m) => `  ${m.id}  ${m.createdAt.slice(0, 16).replace('T', ' ')}  ${m.provider}/${m.model}`)
          .join('\n'),
      };
    },
  },

  '/exit': {
    description: 'quitter',
    run: () => ({ exit: true }),
  },
};

export async function dispatchCommand(input: string, ctx: CommandContext): Promise<CommandResult | null> {
  const [name, ...rest] = input.trim().split(/\s+/);
  const handler = COMMANDS[name];
  if (!handler) return null;
  return handler.run(rest.join(' '), ctx);
}
