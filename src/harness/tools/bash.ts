/**
 * COUCHE 3 — Outil bash : la porte ouverte.
 *
 * Trois garde-fous, tous necessaires :
 *  1. timeout (sinon un `npm run dev` bloque le harness pour toujours)
 *  2. sortie tronquee (sinon un log de 40 Mo detruit le contexte)
 *  3. annulation via AbortSignal (Ctrl+C doit tuer l'enfant, pas juste l'attendre)
 *
 * ⚠️ Ce n'est pas un sandbox : l'outil execute reellement des commandes.
 * La restriction est du ressort de la couche permissions.
 */

import { exec } from 'node:child_process';
import type { Tool, ToolContext, ToolResult } from './types.ts';
import { truncate } from './types.ts';

export type ShellResult = {
  code: number | null;
  stdout: string;
  stderr: string;
  timedOut: boolean;
};

export function runShell(
  command: string,
  opts: { cwd: string; timeoutMs?: number; signal?: AbortSignal; shell?: string },
): Promise<ShellResult> {
  const timeoutMs = opts.timeoutMs ?? 60_000;
  return new Promise((resolve) => {
    const child = exec(
      command,
      {
        cwd: opts.cwd,
        timeout: timeoutMs,
        maxBuffer: 4_000_000,
        killSignal: 'SIGKILL',
        signal: opts.signal,
        shell: opts.shell ?? process.env.HARNESS_SHELL ?? undefined,
        windowsHide: true,
      },
      (error, stdout, stderr) => {
        const code = error && typeof error.code === 'number' ? error.code : error ? 1 : 0;
        resolve({
          code,
          stdout: stdout ?? '',
          stderr: stderr ?? '',
          timedOut: Boolean(error && 'killed' in error && error.killed),
        });
      },
    );
    child.on('error', () => {
      /* deja remonte via le callback */
    });
  });
}

export const bashTool: Tool = {
  name: 'bash',
  description:
    'Execute une commande shell dans le repertoire de travail et renvoie code de sortie, stdout et stderr. A privilegier pour tests, build et git.',
  readOnly: false,
  parameters: {
    type: 'object',
    properties: {
      command: { type: 'string', description: 'Commande a executer' },
      timeout_ms: { type: 'integer', description: 'Timeout en ms, defaut 60000, max 600000' },
    },
    required: ['command'],
  },
  async run(args, ctx: ToolContext): Promise<ToolResult> {
    const command = String(args.command ?? '').trim();
    if (!command) return { content: 'command est vide', isError: true };
    const rawTimeout = Number(args.timeout_ms ?? 60_000);
    const timeoutMs = Math.min(600_000, Math.max(1000, Number.isFinite(rawTimeout) ? rawTimeout : 60_000));

    const started = Date.now();
    const result = await runShell(command, { cwd: ctx.cwd, timeoutMs, signal: ctx.signal });
    // Log de session : ce qui a reellement tourne, son cout en temps et en
    // sortie. La sortie elle-meme n'est PAS persistée (tronquée en mémoire),
    // seul son volume est enregistré.
    ctx.onBash?.({
      cmd: command,
      code: result.code,
      ms: Date.now() - started,
      outBytes: Buffer.byteLength(result.stdout, 'utf8') + Buffer.byteLength(result.stderr, 'utf8'),
      timedOut: result.timedOut,
    });
    const parts: string[] = [];
    parts.push(result.timedOut ? `timeout apres ${timeoutMs} ms` : `code de sortie: ${result.code}`);
    if (result.stdout.trim()) parts.push(`--- stdout ---\n${result.stdout.trimEnd()}`);
    if (result.stderr.trim()) parts.push(`--- stderr ---\n${result.stderr.trimEnd()}`);
    if (!result.stdout.trim() && !result.stderr.trim()) parts.push('(aucune sortie)');

    const content = truncate(parts.join('\n'), ctx.maxOutputChars);
    return {
      content,
      isError: result.code !== 0 || result.timedOut,
      meta: { code: result.code, timedOut: result.timedOut },
    };
  },
};
