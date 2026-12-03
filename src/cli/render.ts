/**
 * COUCHE 10 — Rendu terminal.
 *
 * Un harness se juge aussi sur son feedback : on doit voir, en direct,
 * ce que le modele ecrit, quel outil il demande, et ce que l'outil a repondu.
 * Sans ca, l'utilisateur ne sait pas si l'agent travaille ou s'il est bloque.
 */

import type { AgentEvent } from '../harness/agent.ts';

const ESC = '\u001B[';

export type Renderer = {
  handle(event: AgentEvent): void;
  /** Force un retour a la ligne si une ligne est en cours (avant une question). */
  flushLine(): void;
};

export type RendererOptions = {
  out?: NodeJS.WriteStream;
  color?: boolean;
  /** N'affiche que le texte de l'assistant (mode -p). */
  quiet?: boolean;
  showReasoning?: boolean;
};

export function createRenderer(opts: RendererOptions = {}): Renderer {
  const out = opts.out ?? process.stdout;
  const useColor = opts.color ?? (Boolean(out.isTTY) && !process.env.NO_COLOR);
  const quiet = opts.quiet ?? false;
  const showReasoning = opts.showReasoning ?? false;
  let midLine = false;
  let reasoningOpen = false;

  const paint = (code: string, text: string) => (useColor ? `${ESC}${code}m${text}${ESC}0m` : text);
  const dim = (t: string) => paint('2', t);
  const bold = (t: string) => paint('1', t);
  const cyan = (t: string) => paint('36', t);
  const green = (t: string) => paint('32', t);
  const red = (t: string) => paint('31', t);
  const yellow = (t: string) => paint('33', t);

  const write = (text: string) => {
    out.write(text);
  };

  const ensureNewline = () => {
    if (reasoningOpen) {
      write('\n');
      reasoningOpen = false;
    }
    if (midLine) {
      write('\n');
      midLine = false;
    }
  };

  return {
    flushLine: ensureNewline,

    handle(event) {
      switch (event.type) {
        case 'turn_start':
          if (!quiet && event.step > 1) write(dim(`\n-- iteration ${event.step} --\n`));
          break;

        case 'text':
          if (reasoningOpen) {
            write('\n');
            reasoningOpen = false;
          }
          write(event.delta);
          midLine = !event.delta.endsWith('\n');
          break;

        case 'reasoning':
          if (!showReasoning) break;
          if (!reasoningOpen) {
            ensureNewline();
            write(dim('(reflexion) '));
            reasoningOpen = true;
          }
          write(dim(event.delta));
          break;

        case 'tool_request': {
          if (quiet) break;
          ensureNewline();
          write(`${cyan('\u25CF')} ${bold(event.call.name)}${dim(`(${summarizeArgs(event.args)})`)}\n`);
          break;
        }

        case 'tool_result': {
          if (quiet) break;
          ensureNewline();
          const mark = event.ok ? green('\u2713') : red('\u2717');
          write(`  ${mark} ${dim(event.preview || '(vide)')} ${dim(`[${event.ms} ms]`)}\n`);
          break;
        }

        case 'notice': {
          ensureNewline();
          const prefix = event.level === 'error' ? red('!') : event.level === 'warn' ? yellow('!') : dim('·');
          write(`${prefix} ${event.level === 'info' ? dim(event.text) : event.text}\n`);
          break;
        }

        case 'context': {
          if (quiet) break;
          ensureNewline();
          const bits = [`${event.beforeTokens} \u2192 ${event.afterTokens} tokens`];
          if (event.truncatedToolResults) bits.push(`${event.truncatedToolResults} resultat(s) tronques`);
          if (event.droppedSegments) bits.push(`${event.droppedSegments} segment(s) abandonnes`);
          if (event.hardTruncatedMessages) bits.push(`${event.hardTruncatedMessages} message(s) coupes`);
          write(dim(`\u2702 contexte: ${bits.join(', ')}\n`));
          break;
        }

        case 'usage': {
          if (!quiet) write(dim(`  ${event.budget}\n`));
          break;
        }

        case 'done':
          ensureNewline();
          break;
      }
    },
  };
}

function summarizeArgs(args: Record<string, unknown> | null): string {
  if (!args) return '?';
  const priority = ['path', 'command', 'pattern', 'file'];
  for (const key of priority) {
    const value = args[key];
    if (typeof value === 'string') return `${key}: ${clip(value, 64)}`;
  }
  const first = Object.entries(args)
    .map(([k, v]) => `${k}: ${typeof v === 'string' ? clip(v, 32) : JSON.stringify(v)?.slice(0, 32)}`)
    .slice(0, 2)
    .join(', ');
  return first || 'sans argument';
}

function clip(text: string, max: number): string {
  const flat = text.replace(/\s+/g, ' ');
  return flat.length > max ? `${flat.slice(0, max)}...` : flat;
}
