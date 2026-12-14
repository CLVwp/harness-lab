/**
 * Mini-rendu markdown -> ANSI, pour les réponses de l'agent.
 *
 * Pas de parser complet : on détecte les structures qui valent le coup dans
 * un transcript de terminal (titres, listes, blocs de code, gras, code
 * inline, liens, séparateurs, tableaux) et on les colore avec la palette C.
 * Le texte reste du texte : aucune mise en page qui casserait le flux.
 */

import { C, ESC, paint, truncateVisible } from './ansi.ts';

/** Le texte contient-il assez de markdown pour mériter un bloc rendu ? */
export function hasMarkdown(text: string): boolean {
  return (
    /^(#{1,6} )/m.test(text) ||
    /^```/m.test(text) ||
    /^( [-*+] |\d+\. )/m.test(text) ||
    /^---+$/m.test(text) ||
    /\*\*[^*]+\*\*/.test(text)
  );
}

function inline(text: string): string {
  return text
    .replace(/\*\*([^*]+)\*\*/g, (_m, g) => paint(C.bold, g))
    .replace(/`([^`]+)`/g, (_m, g) => paint(C.accent, g))
    .replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (_m, t, u) => `${paint(C.accent, t)} ${paint(C.faint, `(${u})`)}`);
}

/** Rend le markdown en lignes ANSI (une par ligne affichée). */
export function renderMarkdownAnsi(text: string, width = 80): string[] {
  const out: string[] = [];
  let inCode = false;
  for (const rawLine of text.split('\n')) {
    const line = rawLine.replace(/\s+$/, '');
    if (/^```/.test(line)) {
      if (inCode) {
        out.push(paint(C.faint, '─'.repeat(Math.min(width, 60))));
      } else {
        const lang = line.slice(3).trim();
        out.push(paint(C.accent, `▣ ${lang || 'code'}`) + paint(C.faint, ` ${'─'.repeat(Math.max(0, Math.min(width - 6, 60) - lang.length))}`));
      }
      inCode = !inCode;
      continue;
    }
    if (inCode) {
      // Bloc de code : fond à-plat, texte tel quel (tronqué à la largeur).
      out.push(`${ESC}${C.statusBg}m${truncateVisible(line, width).padEnd(width)}${ESC}0m`);
      continue;
    }
    const h = /^(#{1,6})\s+(.*)$/.exec(line);
    if (h) {
      const style = h[1].length === 1 ? `${C.bold};${C.accent}` : C.bold;
      out.push(paint(style, inline(h[2])));
      continue;
    }
    if (/^---+$/.test(line)) {
      out.push(paint(C.faint, '─'.repeat(Math.min(width, 60))));
      continue;
    }
    const todo = /^(\s*)[-*]\s+\[( |x|X)\]\s+(.*)$/.exec(line);
    if (todo) {
      const mark = todo[3].toLowerCase() === 'x' ? paint(C.ok, '●') : paint(C.faint, '○');
      out.push(`${todo[1]}${mark} ${inline(todo[4])}`);
      continue;
    }
    const li = /^(\s*)[-*]\s+(.*)$/.exec(line);
    if (li) {
      out.push(`${li[1]}${paint(C.accent, '•')} ${inline(li[2])}`);
      continue;
    }
    const ol = /^(\s*)(\d+)\.\s+(.*)$/.exec(line);
    if (ol) {
      out.push(`${ol[1]}${paint(C.muted, `${ol[2]}.`)} ${inline(ol[3])}`);
      continue;
    }
    if (/^\|.*\|$/.test(line)) {
      out.push(inline(line).replace(/\|/g, paint(C.faint, '│')));
      continue;
    }
    out.push(inline(line));
  }
  return out;
}
