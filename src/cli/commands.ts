/**
 * COUCHE 10 — Slash commands.
 *
 * Un harness utilisable expose ses leviers : etat du contexte, cout, session,
 * compaction, outils. Sans ca, l'utilisateur subit au lieu de piloter.
 */

import type { Agent } from '../harness/agent.ts';
import { C, paint } from './ansi.ts';
import { splitSegments } from '../harness/context.ts';
import type { IoGuard } from '../harness/io.ts';
import {
  MODE_INFO,
  normalizeMode,
  setMode,
  type PermissionMode,
  type PermissionPolicy,
} from '../harness/permissions.ts';
import { estimateConversationTokens } from '../harness/tokens.ts';
import { loadPlatform } from '../harness/platform.ts';
import { runShell } from '../harness/tools/bash.ts';
import type { Tool } from '../harness/tools/types.ts';
import { SessionStore, type BashRecord } from '../harness/session.ts';

export type CommandContext = {
  agent: Agent;
  tools: Tool[];
  /** Référence vivante : /resume la remplace, l'agent et la barre d'état la relisent. */
  sessionRef: { current?: SessionStore };
  /** Reprend une session à chaud (id ou préfixe). */
  resumeSession: (idPrefix: string) => Promise<string>;
  provider: string;
  model: string;
  contextBudget: number;
  cwd: string;
  sessionDir: string;
  /** Reference vivante : /mode la mute, l'agent la relit a chaque outil. */
  policy: PermissionPolicy;
  /** Compteur d'écritures disque (protection SSD), alimenté par les outils. */
  io?: IoGuard;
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

  '/mode': {
    description: 'mode de permissions: default | accept | auto | read-only',
    run: (arg, ctx) => {
      const wanted = arg.trim();
      const modes = Object.keys(MODE_INFO) as PermissionMode[];
      if (!wanted) {
        return {
          render: [
            `mode actuel: ${ctx.policy.mode}`,
            ...modes.map((m) => `  ${(m === ctx.policy.mode ? '*' : ' ') + m.padEnd(10)} ${MODE_INFO[m]}`),
          ].join('\n'),
        };
      }
      const mode = normalizeMode(wanted);
      if (!mode) return { render: `mode inconnu: ${wanted} (essayez: ${modes.join(', ')})` };
      setMode(ctx.policy, mode);
      return { render: `mode: ${mode} — ${MODE_INFO[mode]}` };
    },
  },

  '/tools': {
    description: 'liste les outils et leurs permissions effectives',
    run: (_arg, ctx) =>
      ({
        render: ctx.tools
          .map((t) => {
            const decision = ctx.policy.tools[t.name] ?? ctx.policy.default;
            return `  ${t.name.padEnd(12)} ${(t.readOnly ? 'lecture' : 'ecriture').padEnd(9)} ${decision.padEnd(6)} ${t.description.slice(0, 60)}`;
          })
          .join('\n'),
      }) as CommandResult,
  },

  '/context': {
    description: 'etat du contexte, du budget et des permissions',
    run: (_arg, ctx) => {
      const tokens = estimateConversationTokens(ctx.agent.messages);
      return {
        render: [
          `messages      : ${ctx.agent.messages.length}`,
          `contexte      : ~${tokens} tokens (budget ${ctx.contextBudget})`,
          `budget session: ${ctx.agent.budget.summary()}`,
          `provider      : ${ctx.provider} / ${ctx.model}`,
          `shell         : ${loadPlatform(ctx.cwd).shell}`,
          `permissions   : ${ctx.policy.mode} — ${MODE_INFO[ctx.policy.mode]}`,
          `session       : ${ctx.sessionRef.current ? ctx.sessionRef.current.id : '(non persistee)'}`,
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
      if (ctx.sessionRef.current) await ctx.sessionRef.current.rewrite(ctx.agent.messages);
      return { render: 'conversation videe' };
    },
  },

  '/io': {
    description: 'compteur d\'écritures disque de la session (protection SSD)',
    run: (_arg, ctx) => ({ render: ctx.io ? ctx.io.summary() : 'garde-fou I/O inactif' }),
  },

  '/bash': {
    description: 'historique des commandes bash de la session (code, durée, taille de sortie)',
    run: (_arg, ctx) => {
      const log = ctx.sessionRef.current?.bashLog ?? [];
      if (log.length === 0) return { render: 'aucune commande bash dans cette session' };
      const fmtBytes = (n: number): string =>
        n >= 1048576 ? `${(n / 1048576).toFixed(1)} Mo` : n >= 1024 ? `${(n / 1024).toFixed(1)} Ko` : `${n} o`;
      const fmtLine = (b: BashRecord): string => {
        const status = b.timedOut ? 'TIMEOUT' : b.code === 0 ? 'ok ' : `ko(${b.code})`;
        const cmd = b.cmd.length > 90 ? `${b.cmd.slice(0, 90)}…` : b.cmd;
        return `  [${status}] ${(b.ms / 1000).toFixed(1).padStart(6)}s  ${fmtBytes(b.outBytes).padStart(8)}  ${cmd}`;
      };
      const totalOut = log.reduce((s, b) => s + b.outBytes, 0);
      const totalMs = log.reduce((s, b) => s + b.ms, 0);
      const top = [...log].sort((a, b) => b.ms - a.ms).slice(0, 5);
      return {
        render: [
          `bash: ${log.length} commande(s), sortie cumulée ${fmtBytes(totalOut)}, durée cumulée ${(totalMs / 1000).toFixed(1)} s`,
          '',
          'plus longues:',
          ...top.map(fmtLine),
          '',
          'récentes:',
          ...log.slice(-10).map(fmtLine),
        ].join('\n'),
      };
    },
  },

  '/ssd': {
    description: 'santé du disque (wear, LBAs written, erreurs) via smartctl / nvme / diskutil',
    run: async (_arg, ctx) => {
      const pf = loadPlatform(ctx.cwd);
      const q = (s: string) => `"${s.replace(/"/g, '\\"')}"`;
      let command: string;
      if (pf.osKind === 'windows') {
        command =
          'powershell -NoProfile -Command "$dp = Get-PhysicalDisk; ' +
          '$dp | Select-Object FriendlyName,MediaType,HealthStatus | Format-Table -AutoSize; ' +
          'Get-CimInstance -Namespace root/wmi -ClassName MSFT_StorageReliabilityCounter -ErrorAction SilentlyContinue | ' +
          'Select-Object InstanceName,Wear,Temperature,ReadErrorsTotal,WriteErrorsTotal | Format-Table -AutoSize"';
      } else if (pf.osKind === 'mac') {
        command =
          'diskutil info / | grep -Ei "solid state|smart status|media error" ; ' +
          'if command -v smartctl >/dev/null 2>&1; then smartctl -A disk0 2>/dev/null | grep -Ei "wear|percent|written|error|health"; ' +
          'else echo "smartctl absent (brew install smartmontools)"; fi';
      } else {
        command =
          `dev=$(df -P ${q(ctx.cwd)} | awk 'NR==2{print $1}'); ` +
          'case "$dev" in /dev/nvme*) nvme smart-log "$dev" 2>/dev/null | grep -Ei "wear|percent|used|written|error|critical";; ' +
          '/dev/*) smartctl -A "$dev" 2>/dev/null | grep -Ei "wear|percent|used|written|error" || echo "smartctl absent (apt-get install smartmontools)";; ' +
          '*) echo "device racine: $dev";; esac';
      }
      const res = await runShell(command, { cwd: ctx.cwd, timeoutMs: 15_000, shell: pf.shell });
      const all = `${res.stdout}\n${res.stderr}`;
      const interesting = all
        .split('\n')
        .map((l) => l.trim())
        .filter((l) => l && /wear|percent|used|written|error|health|smart|solid state|critical|temperature|media/i.test(l));
      const body = interesting.length > 0 ? interesting.slice(0, 30).join('\n') : all.trim().split('\n').slice(0, 20).join('\n');
      const wearSeen = interesting.some((l) => /wear|percent|used|written/i.test(l));
      const note = wearSeen
        ? ''
        : 'note: wear / LBAs written non lisibles ici (droits insuffisants ?) — /io suit au moins les écritures du harness.';
      return {
        render: [
          `disque de ${ctx.cwd} (${pf.osKind}, ${res.timedOut ? 'timeout' : `code ${res.code}`})`,
          body || '(aucune donnée SMART lisible)',
          note,
        ]
          .filter(Boolean)
          .join('\n'),
      };
    },
  },

  '/sessions': {
    description: 'liste les sessions (chemin, taille, aperçu) — reprendre: /resume <id>',
    run: async (_arg, ctx) => {
      const infos = await SessionStore.inspect(ctx.sessionDir);
      if (infos.length === 0) {
        return { render: `aucune session dans ${ctx.sessionDir}` };
      }
      const fmtKo = (b: number) => (b >= 1048576 ? `${(b / 1048576).toFixed(1)} Mo` : `${(b / 1024).toFixed(0)} Ko`);
      const lines = infos.map(
        (s) =>
          `  ${s.id}  ${s.createdAt.slice(0, 16).replace('T', ' ')}  ${s.provider}/${s.model}  ${s.messages} msg  ${fmtKo(s.bytes)}\n` +
          `    ${paint(C.faint, JSON.stringify(s.firstUser ?? ''))}`,
      );
      return {
        render: [
          `sessions dans ${ctx.sessionDir} (${infos.length})`,
          ...lines,
          '',
          paint(C.dim, 'reprendre : tape /resume puis choisis dans la palette (↑↓, Tab, clic) — ou /resume <id>'),
        ].join('\n'),
      };
    },
  },

  '/resume': {
    description: 'reprendre une session à chaud (id ou préfixe) : /resume <id>',
    run: async (arg, ctx) => {
      const id = arg.trim();
      if (!id) return { render: 'usage: /resume <id ou préfixe> — /sessions liste les ids' };
      return { render: await ctx.resumeSession(id) };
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
