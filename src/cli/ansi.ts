/**
 * COUCHE 10 — ANSI, la partie ingrate de l'affichage.
 *
 * Un TUI manipule des lignes deja colorees par le renderer. Deux pieges :
 *  - `line.length` compte les sequences d'echappement, qui n'occupent aucune
 *    colonne : on croit deborder alors qu'on tient dans la largeur, et
 *    inversement.
 *  - couper une ligne au milieu d'une couleur la laisse "fuir" sur les lignes
 *    suivantes (un terminal n'oublie pas un `\u001b[2m` orphelin).
 *
 * D'ou trois fonctions qui mesurent et coupent en largeur VISIBLE, et qui
 * referment/reaffichent les couleurs autour des coupures.
 *
 * ponytail: un caractere large (CJK, emoji) compte pour 1 ici alors qu'un vrai
 * terminal lui donne 2 colonnes. A corriger si un modele en sort souvent.
 */

export const ESC = '\u001B[';

/**
 * Palette de la TUI : un ramp de neutres graphite + UN accent (ambre doux),
 * et des sémantiques atténués (256-color) pour ok/err/warn. Pas de 16-color
 * vifs : la chrome reste quiet, seul le contenu de l'agent porte la vie.
 */
export const C = {
  dim: '2',
  bold: '1',
  accent: '38;5;179', // ambre doux : prompt, nom d'outil, mode actif
  ok: '38;5;108', // vert sauge
  err: '38;5;167', // rouge brique
  warn: '38;5;138', // ocre
  muted: '38;5;245', // texte secondaire sur fond sombre
  faint: '38;5;240', // hairlines, séparateurs
  statusBg: '48;5;236', // à-plat de la barre d'etat (pas de video inverse)
} as const;

/** Enveloppe `text` dans un code SGR (no-op si `color` est false). */
export function paint(code: string, text: string, color = true): string {
  return color ? `${ESC}${code}m${text}${ESC}0m` : text;
}

/**
 * Marqueurs de blocs pliables (folds) : le renderer les émet sur une ligne à
 * part, le Transcript les consomme et tague les lignes entre les deux.
 * \u0001<id>\u0001 = ouvre, \u0002<id>\u0002 = ferme. Jamais affichés.
 */
export const FOLD_OPEN = '\u0001';
export const FOLD_CLOSE = '\u0002';

/**
 * Marqueurs de région remplaçable : le renderer entoure la réponse textuelle
 * d'un tour entre REGION_OPEN et REGION_CLOSE ; si elle contient du markdown,
 * le rendu suit entre REGION_CLOSE et REGION_REPLACE_END et le Transcript
 * remplace le brut par le rendu (le bloc markdown "pop" à la place du texte).
 */
export const REGION_OPEN = '\u0003';
export const REGION_CLOSE = '\u0004';
export const REGION_REPLACE_END = '\u0005';

/** Retire toutes les sequences SGR (pour copier du texte propre). */
export function stripAnsi(text: string): string {
  return text.replace(/\u001B\[[0-9;]*m/g, '');
}

/** Longueur de la sequence SGR commencant a `i` (0 si ce n'en est pas une). */
function sgrAt(text: string, i: number): number {
  if (text[i] !== '\u001B' || text[i + 1] !== '[') return 0;
  let j = i + 2;
  while (j < text.length && /[0-9;]/.test(text[j])) j += 1;
  return text[j] === 'm' ? j + 1 - i : 0;
}

export function visibleLength(text: string): number {
  let n = 0;
  for (let i = 0; i < text.length; ) {
    const sgr = sgrAt(text, i);
    if (sgr > 0) {
      i += sgr;
      continue;
    }
    n += 1;
    i += 1;
  }
  return n;
}

/** Coupe a `width` colonnes visibles, en refermant les couleurs ouvertes. */
export function truncateVisible(text: string, width: number): string {
  if (width <= 0) return '';
  let out = '';
  let used = 0;
  let open = false;
  for (let i = 0; i < text.length; ) {
    const sgr = sgrAt(text, i);
    if (sgr > 0) {
      out += text.slice(i, i + sgr);
      open = true;
      i += sgr;
      continue;
    }
    if (used >= width) return open ? `${out}${ESC}0m` : out;
    out += text[i];
    used += 1;
    i += 1;
  }
  return out;
}

/**
 * Sous-chaine par colonnes VISIBLES [start, end) — c'est ce qui permet de
 * copier au caractere pres et de surligner un fragment sans casser les SGR.
 * Un caractere large compte encore pour 1 (voir la note en tete de fichier).
 */
export function sliceVisible(text: string, start: number, end: number): string {
  let out = '';
  let used = 0;
  let open = false;
  for (let i = 0; i < text.length; ) {
    const sgr = sgrAt(text, i);
    if (sgr > 0) {
      out += text.slice(i, i + sgr);
      open = true;
      i += sgr;
      continue;
    }
    if (used >= end) break;
    if (used >= start) out += text[i];
    used += 1;
    i += 1;
  }
  return open ? `${out}${ESC}0m` : out;
}

export function padVisible(text: string, width: number): string {
  const clipped = truncateVisible(text, width);
  const missing = width - visibleLength(clipped);
  return missing > 0 ? `${clipped}${' '.repeat(missing)}` : clipped;
}

export function wrapAnsi(text: string, width: number): string[] {
  const max = Math.max(1, width);
  const out: string[] = [];
  for (const raw of text.split('\n')) out.push(...wrapLine(raw, max));
  return out;
}

type Token = { kind: 'sgr'; params: string } | { kind: 'text'; text: string };

function tokenize(raw: string): Token[] {
  const tokens: Token[] = [];
  let buf = '';
  for (let i = 0; i < raw.length; ) {
    const sgr = sgrAt(raw, i);
    if (sgr > 0) {
      if (buf) tokens.push({ kind: 'text', text: buf });
      buf = '';
      tokens.push({ kind: 'sgr', params: raw.slice(i + 2, i + sgr - 1) });
      i += sgr;
      continue;
    }
    buf += raw[i];
    i += 1;
  }
  if (buf) tokens.push({ kind: 'text', text: buf });
  return tokens;
}

function wrapLine(raw: string, max: number): string[] {
  const lines: string[] = [];
  const active: string[] = [];
  let line = '';
  let used = 0;

  const breakLine = () => {
    lines.push(active.length > 0 ? `${line}${ESC}0m` : line);
    line = active.map((p) => `${ESC}${p}m`).join('');
    used = 0;
  };

  for (const token of tokenize(raw)) {
    if (token.kind === 'sgr') {
      line += `${ESC}${token.params}m`;
      if (token.params === '' || token.params === '0') active.length = 0;
      else active.push(token.params);
      continue;
    }
    for (const piece of token.text.split(/(\s+)/)) {
      if (piece === '') continue;
      if (/^\s+$/.test(piece)) {
        if (used === 0) continue;
        if (used + piece.length >= max) {
          breakLine();
          continue;
        }
        line += piece;
        used += piece.length;
        continue;
      }
      let word = piece;
      while (word.length > 0) {
        const room = max - used;
        if (word.length <= room) {
          line += word;
          used += word.length;
          word = '';
        } else if (used === 0) {
          // Mot plus long que la ligne : on le coupe au dur.
          line += word.slice(0, max);
          used = max;
          word = word.slice(max);
          breakLine();
        } else {
          breakLine();
        }
      }
    }
  }

  if (used > 0 || lines.length === 0) {
    lines.push(active.length > 0 ? `${line}${ESC}0m` : line);
  }
  return lines;
}
