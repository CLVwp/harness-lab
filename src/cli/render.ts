/**
 * COUCHE 10 — Rendu terminal.
 *
 * Un harness se juge aussi sur son feedback : on doit voir, en direct,
 * ce que le modele ecrit, quel outil il demande, et ce que l'outil a repondu.
 * Sans ca, l'utilisateur ne sait pas si l'agent travaille ou s'il est bloque.
 */

import type { AgentEvent } from '../harness/agent.ts';
import { C, FOLD_CLOSE, FOLD_OPEN, paint, REGION_CLOSE, REGION_OPEN, REGION_REPLACE_END } from './ansi.ts';
import { hasMarkdown, renderMarkdownAnsi } from './markdown.ts';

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

  const dim = (t: string) => paint(C.dim, t, useColor);
  const bold = (t: string) => paint(C.bold, t, useColor);
  const accent = (t: string) => paint(C.accent, t, useColor);
  const okC = (t: string) => paint(C.ok, t, useColor);
  const errC = (t: string) => paint(C.err, t, useColor);
  const warnC = (t: string) => paint(C.warn, t, useColor);

  const write = (text: string) => {
    out.write(text);
  };

  let foldSeq = 0;
  /** Texte accumulé du tour en cours, pour détecter le markdown à la fin. */
  let turnText = '';
  /** Une région remplaçable (réponse textuelle) est-elle ouverte ? */
  let regionOpen = false;

  const ensureNewline = () => {
    if (reasoningOpen) {
      // Ferme le bloc pliable de reflexion avant de passer a la suite.
      write(`${FOLD_CLOSE}r${FOLD_CLOSE}\n`);
      write('\n');
      reasoningOpen = false;
    }
    if (midLine) {
      write('\n');
      midLine = false;
    }
  };

  /**
   * Ouvre une région remplaçable avant le premier texte d'un tour : si la
   * réponse contient du markdown, le Transcript remplacera le brut par le
   * rendu (bloc dédié) à la fermeture de la région.
   */
  const maybeOpenRegion = () => {
    if (regionOpen) return;
    write(`${REGION_OPEN}\n`);
    regionOpen = true;
    turnText = '';
  };

  const closeRegion = () => {
    if (!regionOpen) return;
    regionOpen = false;
    if (hasMarkdown(turnText)) {
      write(`${REGION_CLOSE}\n`);
      for (const line of renderMarkdownAnsi(turnText)) write(`${line}\n`);
      write(`${REGION_REPLACE_END}\n`);
    } else {
      write(`${REGION_CLOSE}\n`);
    }
    turnText = '';
  };

  return {
    flushLine: ensureNewline,

    handle(event) {
      switch (event.type) {
        case 'turn_start':
          if (!quiet && event.step > 1) write(dim(`\n-- tour ${event.step} --\n`));
          break;

        case 'text':
          if (reasoningOpen) ensureNewline(); // ferme aussi le fold de reflexion
          maybeOpenRegion();
          turnText += event.delta;
          write(event.delta);
          midLine = !event.delta.endsWith('\n');
          break;

        case 'reasoning':
          if (!showReasoning) break;
          if (!reasoningOpen) {
            ensureNewline();
            // Bloc pliable : tout le thinking vit entre les marqueurs de fold.
            write(`${FOLD_OPEN}r${FOLD_OPEN}\n`);
            write(dim('(réflexion) '));
            reasoningOpen = true;
          }
          write(dim(event.delta));
          break;

        case 'tool_request': {
          if (quiet) break;
          closeRegion();
          ensureNewline();
          // Signature : fleche accent + nom d'outil en gras, args en dim.
          write(`${accent('\u25B8')} ${bold(event.call.name)} ${dim(`(${summarizeArgs(event.args)})`)}\n`);
          break;
        }

        case 'tool_result': {
          if (quiet) break;
          ensureNewline();
          const mark = event.ok ? okC('\u2713') : errC('\u2717');
          const lines = event.content.split('\n');
          if (lines.length <= 3) {
            write(`  ${mark} ${dim(event.preview || '(vide)')} ${dim(`[${event.ms} ms]`)}\n`);
          } else {
            // Sortie longue = bloc pliable : le contenu complet est dans le
            // transcript, replié par défaut (clic pour déplier). Le marqueur
            // "[... sortie tronquée : N caracteres omis ...]" reste visible
            // dans le bloc : c'est lui qui explique la troncature.
            foldSeq += 1;
            const id = `t${foldSeq}`;
            write(`${FOLD_OPEN}${id}${FOLD_OPEN}\n`);
            write(`  ${mark} ${dim(lines[0])} ${dim(`[${event.ms} ms]`)}\n`);
            for (const line of lines.slice(1)) write(`${line}\n`);
            write(`${FOLD_CLOSE}${id}${FOLD_CLOSE}\n`);
          }
          break;
        }

        case 'notice': {
          closeRegion();
          ensureNewline();
          const prefix = event.level === 'error' ? errC('!') : event.level === 'warn' ? warnC('!') : dim('\u00B7');
          write(`${prefix} ${event.level === 'info' ? dim(event.text) : event.text}\n`);
          break;
        }

        case 'context': {
          if (quiet) break;
          closeRegion();
          ensureNewline();
          const bits = [`${event.beforeTokens} \u2192 ${event.afterTokens} tokens`];
          if (event.truncatedToolResults) bits.push(`${event.truncatedToolResults} resultat(s) tronques`);
          if (event.droppedSegments) bits.push(`${event.droppedSegments} segment(s) abandonnes`);
          if (event.hardTruncatedMessages) bits.push(`${event.hardTruncatedMessages} message(s) coupes`);
          write(dim(`contexte: ${bits.join(', ')}\n`));
          break;
        }

        case 'usage': {
          if (!quiet) write(dim(`  ${event.budget}\n`));
          break;
        }

        case 'done':
          closeRegion();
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
