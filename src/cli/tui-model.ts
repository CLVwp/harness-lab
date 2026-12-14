/**
 * COUCHE 10 — L'etat de la TUI, sans terminal.
 *
 * Tout ce qui decide "ce qui s'affiche" et "ce que fait cette touche" vit ici,
 * en fonctions pures : c'est testable sans pty, et c'est la seule facon de
 * deboguer une interface en mode brut autrement qu'a l'oeil.
 *
 * `screen.ts` fournit les touches, `tui.ts` fait le lien avec l'agent ;
 * entre les deux, ce fichier ne connait que des chaines et des nombres.
 */

import { C, ESC, paint, padVisible, truncateVisible, visibleLength } from './ansi.ts';
import type { Key } from './screen.ts';

export type CommandInfo = { name: string; description: string };

export type TuiState = {
  input: string;
  /** Position du curseur dans `input` (index de caractere). */
  cursor: number;
  history: string[];
  /** -1 = on edite une nouvelle ligne (pas dans l'historique). */
  historyIndex: number;
  /** Lignes remontees depuis le bas du transcript. */
  scroll: number;
  /** Index selectionne dans la palette de commandes. */
  selected: number;
  busy: boolean;
  /** Prefixe de la ligne de saisie : `› ` ou une question d'approbation. */
  promptLabel: string;
};

export function initialState(promptLabel = '\u203A '): TuiState {
  return {
    input: '',
    cursor: 0,
    history: [],
    historyIndex: -1,
    scroll: 0,
    selected: 0,
    busy: false,
    promptLabel,
  };
}

export type Action =
  | { kind: 'submit'; text: string }
  | { kind: 'exit' }
  | { kind: 'abort' }
  | { kind: 'clear' }
  | null;

/** Commandes proposees quand la saisie commence par `/`. */
export function paletteItems(input: string, commands: CommandInfo[]): CommandInfo[] | null {
  if (!input.startsWith('/') || /\s/.test(input)) return null;
  const items = commands.filter((c) => c.name.startsWith(input));
  return items.length > 0 ? items : null;
}

const MAX_PALETTE_ROWS = 8;

/** Lignes occupees par la palette, et 1-based row de son premier element. */
export function paletteLayout(rows: number, count: number): { top: number; count: number } {
  const visible = Math.max(0, Math.min(count, MAX_PALETTE_ROWS, rows - 4));
  return { top: rows - 1 - visible, count: visible };
}

export type ReduceOpts = {
  commands: CommandInfo[];
  /** Hauteur du transcript visible (pour PageUp/PageDown). */
  page: number;
  /** 1-based row du premier element de palette, et nombre de lignes visibles. */
  paletteTop: number;
  paletteCount: number;
};

export function reduce(state: TuiState, key: Key, opts: ReduceOpts): { state: TuiState; action: Action } {
  const next: TuiState = { ...state };
  const items = paletteItems(next.input, opts.commands);
  const open = items !== null;
  const done = (action: Action = null) => ({ state: next, action });

  const clampSelected = () => {
    const count = items?.length ?? 0;
    next.selected = count === 0 ? 0 : Math.min(Math.max(0, next.selected), count - 1);
  };
  const insert = (text: string) => {
    next.input = next.input.slice(0, next.cursor) + text + next.input.slice(next.cursor);
    next.cursor += text.length;
    next.historyIndex = -1;
    clampSelected();
  };

  switch (key.name) {
    case 'char':
      insert(key.text);
      return done();

    case 'enter': {
      if (open && items) return done({ kind: 'submit', text: items[next.selected].name });
      const text = next.input.trim();
      if (!text) return done();
      return done({ kind: 'submit', text });
    }

    case 'tab': {
      if (!open || !items) return done();
      next.input = items[next.selected].name;
      next.cursor = next.input.length;
      return done();
    }

    case 'left':
      next.cursor = Math.max(0, next.cursor - 1);
      return done();
    case 'right':
      next.cursor = Math.min(next.input.length, next.cursor + 1);
      return done();
    case 'home':
    case 'ctrl-a':
      next.cursor = 0;
      return done();
    case 'end':
    case 'ctrl-e':
      next.cursor = next.input.length;
      return done();

    case 'backspace':
      if (next.cursor > 0) {
        next.input = next.input.slice(0, next.cursor - 1) + next.input.slice(next.cursor);
        next.cursor -= 1;
        next.historyIndex = -1;
        clampSelected();
      }
      return done();

    case 'delete':
      if (next.cursor < next.input.length) {
        next.input = next.input.slice(0, next.cursor) + next.input.slice(next.cursor + 1);
        next.historyIndex = -1;
        clampSelected();
      }
      return done();

    case 'ctrl-u':
      next.input = next.input.slice(next.cursor);
      next.cursor = 0;
      next.historyIndex = -1;
      clampSelected();
      return done();

    case 'ctrl-w': {
      const head = next.input.slice(0, next.cursor).replace(/\S*\s*$/, '');
      next.input = head + next.input.slice(next.cursor);
      next.cursor = head.length;
      next.historyIndex = -1;
      clampSelected();
      return done();
    }

    case 'escape':
      next.input = '';
      next.cursor = 0;
      next.selected = 0;
      next.historyIndex = -1;
      return done();

    case 'up':
    case 'down': {
      if (open) {
        const step = key.name === 'up' ? -1 : 1;
        next.selected = (next.selected + step + items!.length) % items!.length;
        return done();
      }
      if (next.history.length === 0) return done();
      const step = key.name === 'up' ? -1 : 1;
      // -1 = la ligne qu'on etait en train d'ecrire.
      const from = next.historyIndex === -1 ? next.history.length : next.historyIndex;
      const to = Math.min(next.history.length, Math.max(0, from + (key.name === 'up' ? -1 : 1)));
      next.historyIndex = to >= next.history.length ? -1 : to;
      next.input = next.historyIndex === -1 ? '' : next.history[next.historyIndex];
      next.cursor = next.input.length;
      return done();
    }

    case 'pgup':
      next.scroll = Math.max(0, next.scroll - Math.max(1, opts.page));
      return done();
    case 'pgdn':
      next.scroll = Math.max(0, next.scroll + Math.max(1, opts.page));
      return done();
    case 'wheel':
      next.scroll = Math.max(0, next.scroll + (key.direction === 'up' ? 3 : -3));
      return done();

    case 'click': {
      if (!open || !items || opts.paletteCount === 0) return done();
      const index = key.y - opts.paletteTop;
      if (index < 0 || index >= opts.paletteCount) return done();
      next.selected = index;
      return done({ kind: 'submit', text: items[index].name });
    }

    case 'ctrl-c':
      return done({ kind: 'abort' });
    case 'ctrl-d':
      return done({ kind: 'exit' });
    case 'ctrl-l':
      return done({ kind: 'clear' });

    default:
      return done();
  }
}

export type Frame = {
  lines: string[];
  cursor: { row: number; col: number } | null;
  paletteTop: number;
  paletteCount: number;
};

/**
 * Compose l'ecran complet : transcript (defilant) + palette + saisie + barre
 * d'etat. Renvoie exactement `rows` lignes, deja coupees a `cols`.
 */
export function buildFrame(args: {
  transcript: string[];
  state: TuiState;
  /** Segments de la barre d'etat ; le premier (le mode) prend l'accent. */
  status: string[];
  items: CommandInfo[] | null;
  cols: number;
  rows: number;
}): Frame {
  const { transcript, state, status, items, cols, rows } = args;
  const lines = new Array<string>(rows).fill('');
  const itemsCount = items?.length ?? 0;
  const palette = itemsCount > 0 ? paletteLayout(rows, itemsCount) : { top: rows - 1, count: 0 };

  // --- Transcript : on l'ancre en bas, `scroll` remonte dans le passe.
  const viewport = Math.max(1, palette.top - 1);
  const maxScroll = Math.max(0, transcript.length - viewport);
  const scroll = Math.min(Math.max(0, state.scroll), maxScroll);
  const end = Math.max(0, transcript.length - scroll);
  const start = Math.max(0, end - viewport);
  for (let i = 0; i < end - start; i += 1) lines[i] = truncateVisible(transcript[start + i], cols);

  // --- Palette, juste au-dessus de la saisie. Selection sobre : fleche accent
  // + nom en clair ; le reste en atténué. Plus de video inverse.
  if (palette.count > 0 && items) {
    const selected = Math.min(state.selected, items.length - 1);
    for (let i = 0; i < palette.count; i += 1) {
      const item = items[i];
      const name = item.name.padEnd(10);
      const line =
        i === selected
          ? `${paint(C.accent, '\u203A ')}${name} ${paint(C.muted, item.description)}`
          : `  ${paint(C.muted, name)} ${paint(C.faint, item.description)}`;
      lines[palette.top + i - 1] = padVisible(line, cols);
    }
  }

  // --- Ligne de saisie. Le label (›) prend l'accent ; le decalage horizontal
  // ne s'applique qu'a `input`, jamais au label, pour ne pas couper une SGR.
  const label = state.promptLabel;
  const labelW = visibleLength(label);
  let shift = 0;
  if (labelW + state.input.length >= cols) shift = labelW + state.input.length - (cols - 1);
  lines[rows - 2] = `${paint(C.accent, label)}${truncateVisible(state.input.slice(shift), Math.max(1, cols - labelW - 1))}`;

  // --- Barre d'etat : derniere ligne, à-plat gris (pas de video inverse),
  // premier segment (le mode) en accent, séparateurs en hairline.
  const seg = status
    .map((s, i) => (i === 0 ? paint(C.accent, s) : paint(C.muted, s)))
    .join(paint(C.faint, ' \u00B7 '));
  const clipped = truncateVisible(seg, cols);
  const pad = ' '.repeat(Math.max(0, cols - visibleLength(clipped)));
  lines[rows - 1] = `${ESC}${C.statusBg}m${clipped}${pad}${ESC}0m`;

  const cursorCol = Math.max(1, Math.min(cols, labelW + state.cursor - shift + 1));
  return {
    lines,
    cursor: { row: rows - 1, col: cursorCol },
    paletteTop: palette.top,
    paletteCount: palette.count,
  };
}
