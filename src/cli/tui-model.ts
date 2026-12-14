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

import { C, ESC, paint, padVisible, sliceVisible, stripAnsi, truncateVisible, visibleLength } from './ansi.ts';
import type { Key } from './screen.ts';

export type CommandInfo = { name: string; description: string };

/**
 * Ancre et curseur de la sélection souris, inclusifs, en coordonnées de la vue
 * (ligne wrappée + colonne visible). `from` est le point d'appui du clic, `to`
 * suit la souris : le sens du glisser n'a pas d'importance, on trie à l'usage.
 */
export type Selection = { fromRow: number; fromCol: number; toRow: number; toCol: number };

/** Extrémités de la sélection, de la première à la dernière (inclusives). */
export function selectionBounds(sel: Selection): { a: { row: number; col: number }; b: { row: number; col: number } } {
  const before = sel.fromRow < sel.toRow || (sel.fromRow === sel.toRow && sel.fromCol <= sel.toCol);
  return before
    ? { a: { row: sel.fromRow, col: sel.fromCol }, b: { row: sel.toRow, col: sel.toCol } }
    : { a: { row: sel.toRow, col: sel.toCol }, b: { row: sel.fromRow, col: sel.fromCol } };
}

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
  /**
   * Sélection souris dans le transcript, au CARACTERE : ligne wrappée + colonne
   * visible. Une sélection a la ligne (comme avant) rend la copie inutilisable
   * dès qu'on veut trois mots au milieu d'une réponse.
   */
  selection: Selection | null;
  /** Folds pliés manuellement : id -> true/false (absent = auto selon la taille). */
  folded: Record<string, boolean>;
  /** Message temporaire affiché dans la barre d'état (copie, etc.). */
  notice: { text: string; until: number } | null;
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
    selection: null,
    folded: {},
    notice: null,
  };
}

export type Action =
  | { kind: 'submit'; text: string }
  | { kind: 'exit' }
  | { kind: 'abort' }
  | { kind: 'clear' }
  | { kind: 'copy' }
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
  /**
   * row 0-based (dans la vue) -> bloc pliable cliquable, avec son état effectif.
   * `buildFrame` le calcule : `reduce` ne peut pas le deviner (un bloc est
   * replié d'office au-delà de FOLD_AUTO_LINES).
   */
  foldRows?: Map<number, { id: string; folded: boolean }>;
  /** Premier élément de palette affiché (la fenêtre suit la sélection). */
  paletteFirst?: number;
  /** row 0-based -> index de ligne wrappée du transcript (mapping clic/sélection). */
  rowMap?: number[];
  /** Remplace paletteItems : permet à la palette de proposer les sessions (/resume). */
  resolveItems?: (input: string) => CommandInfo[] | null;
};

export function reduce(state: TuiState, key: Key, opts: ReduceOpts): { state: TuiState; action: Action } {
  const next: TuiState = { ...state };
  const items = opts.resolveItems ? opts.resolveItems(next.input) : paletteItems(next.input, opts.commands);
  const open = items !== null;
  const done = (action: Action = null) => ({ state: next, action });

  // Toute édition clavier fait tomber la sélection souris.
  if (!['click', 'drag', 'mouseup', 'wheel', 'pgup', 'pgdn', 'up', 'down'].includes(key.name)) {
    next.selection = null;
  }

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
      // -1 = la ligne qu'on etait en train d'ecrire.
      const from = next.historyIndex === -1 ? next.history.length : next.historyIndex;
      const to = Math.min(next.history.length, Math.max(0, from + (key.name === 'up' ? -1 : 1)));
      next.historyIndex = to >= next.history.length ? -1 : to;
      next.input = next.historyIndex === -1 ? '' : next.history[next.historyIndex];
      next.cursor = next.input.length;
      return done();
    }

    case 'pgup':
      // `scroll` se compte depuis le bas : remonter dans le passe l'augmente.
      next.scroll = Math.max(0, next.scroll + Math.max(1, opts.page));
      return done();
    case 'pgdn':
      next.scroll = Math.max(0, next.scroll - Math.max(1, opts.page));
      return done();
    case 'wheel':
      next.scroll = Math.max(0, next.scroll + (key.direction === 'up' ? 3 : -3));
      return done();

    case 'click': {
      // 1) Clic dans la palette : exécute la commande cliquée. La fenêtre a pu
      // défiler (12 commandes, 8 lignes) : `paletteFirst` donne le decalage.
      const first = opts.paletteFirst ?? 0;
      if (open && items && opts.paletteCount > 0) {
        const index = key.y - opts.paletteTop;
        const item = index >= 0 && index < opts.paletteCount ? items[first + index] : undefined;
        if (item) {
          next.selected = first + index;
          return done({ kind: 'submit', text: item.name });
        }
      }
      const row0 = key.y - 1;
      // 2) Clic sur un bloc pliable : bascule replié/déplié.
      const fold = opts.foldRows?.get(row0);
      if (fold) {
        next.folded = { ...next.folded, [fold.id]: !fold.folded };
        return done();
      }
      // 3) Clic dans le transcript : démarre une sélection souris. Ailleurs
      // (palette, saisie, barre d'état) il n'y a pas de ligne à sélectionner.
      const wrapped = opts.rowMap?.[row0];
      if (wrapped === undefined) return done();
      const col = Math.max(0, key.x - 1);
      next.selection = { fromRow: wrapped, fromCol: col, toRow: wrapped, toCol: col };
      return done();
    }

    case 'drag': {
      if (!next.selection) return done();
      const wrapped = opts.rowMap?.[key.y - 1];
      if (wrapped === undefined) return done();
      next.selection = { ...next.selection, toRow: wrapped, toCol: Math.max(0, key.x - 1) };
      return done();
    }

    case 'mouseup': {
      // Fin de sélection : l'action 'copy' déclenche le presse-papiers côté
      // tui.ts. Un simple clic (ancre = curseur) ne copie rien — sinon le
      // presse-papiers de l'utilisateur saute a chaque clic malheureux.
      const sel = next.selection;
      const moved = sel !== null && (sel.fromRow !== sel.toRow || sel.fromCol !== sel.toCol);
      return done(moved ? { kind: 'copy' } : null);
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
  /** Premier élément de palette affiché (décalage de la fenêtre). */
  paletteFirst: number;
  /** row 0-based (dans la vue) -> bloc pliable cliquable + son état. */
  foldRows: Map<number, { id: string; folded: boolean }>;
  /** row 0-based (dans la vue) -> index de ligne wrappée du transcript. */
  rowMap: number[];
  /** Décalage appliqué, borné à ce que le transcript permet de remonter. */
  scroll: number;
};

/** Un bloc pliable est replié par défaut au-delà de ce nombre de lignes. */
export const FOLD_AUTO_LINES = 6;

/**
 * Premier élément de palette affiché : la fenêtre glisse juste assez pour que
 * la sélection reste visible (sinon les flèches sortent de l'écran et Entrée
 * lance une commande invisible).
 */
export function paletteWindow(total: number, visible: number, selected: number): number {
  return Math.max(0, Math.min(selected - visible + 1, total - visible));
}

export type FoldInfo = { id: string; from: number; to: number }; // index wrapped, `to` exclusif

/**
 * Vidéo inverse sur `[start, end)` en colonnes visibles. Le fragment surligné
 * est remis à plat : une SGR interne (`\u001b[0m`) couperait la vidéo inverse
 * au milieu de la sélection et on croirait qu'elle s'arrête là.
 */
function highlightSpan(line: string, start: number, end: number): string {
  const len = visibleLength(line);
  const s = Math.min(Math.max(0, start), len);
  const e = Math.min(Math.max(s, end), len);
  if (e <= s) return line;
  const head = sliceVisible(line, 0, s);
  const body = stripAnsi(sliceVisible(line, s, e));
  const tail = sliceVisible(line, e, len);
  return `${head}${ESC}7m${body}${ESC}0m${tail}`;
}

/**
 * Compose l'ecran complet : transcript (defilant, avec folds pliables et
 * sélection souris) + palette + saisie + barre d'etat. Renvoie exactement
 * `rows` lignes, deja coupees a `cols`.
 */
export function buildFrame(args: {
  transcript: string[];
  state: TuiState;
  /** Segments de la barre d'etat ; le premier (le mode) prend l'accent. */
  status: string[];
  items: CommandInfo[] | null;
  cols: number;
  rows: number;
  /** Blocs pliables du transcript (index wrapped). */
  folds?: FoldInfo[];
  /** Sélection souris (coordonnées de la vue, au caractère). */
  selection?: Selection | null;
}): Frame {
  const { transcript, state, status, items, cols, rows } = args;
  const folds = args.folds ?? [];
  const selection = args.selection ?? state.selection ?? null;
  const lines = new Array<string>(rows).fill('');
  const itemsCount = items?.length ?? 0;
  const palette = itemsCount > 0 ? paletteLayout(rows, itemsCount) : { top: rows - 1, count: 0 };

  // --- Pliage : un fold replié devient une seule ligne de résumé cliquable.
  const foldByStart = new Map<number, FoldInfo>();
  for (const f of folds) foldByStart.set(f.from, f);
  const isFolded = (f: FoldInfo): boolean => state.folded[f.id] ?? f.to - f.from > FOLD_AUTO_LINES;

  const display: string[] = [];
  const rowMapAll: number[] = [];
  const foldRowsAll = new Map<number, { id: string; folded: boolean }>();
  let i = 0;
  while (i < transcript.length) {
    const f = foldByStart.get(i);
    if (f && isFolded(f)) {
      const count = f.to - f.from;
      const body = transcript.slice(f.from, f.to).join('\n');
      const truncated = /tronqu/i.test(body);
      // Le résumé s'adapte : sur une fenêtre étroite, le mode d'emploi saute
      // avant le contenu.
      const hint = cols >= 56 ? ' — clic pour déplier' : '';
      const suffix = `  … ${count} lignes${truncated ? ' · sortie tronquée' : ''}${hint}`;
      const first = truncateVisible(transcript[f.from], Math.max(8, cols - suffix.length));
      display.push(`${first}${paint(C.faint, suffix)}`);
      rowMapAll.push(f.from);
      foldRowsAll.set(display.length - 1, { id: f.id, folded: true });
      i = f.to;
    } else {
      // Un bloc déplié reste cliquable sur sa première ligne : sinon on ne
      // pourrait plus jamais le replier.
      if (f) foldRowsAll.set(display.length, { id: f.id, folded: false });
      display.push(transcript[i]);
      rowMapAll.push(i);
      i += 1;
    }
  }

  // --- Transcript : on l'ancre en bas, `scroll` remonte dans le passe.
  const viewport = Math.max(1, palette.top - 1);
  const maxScroll = Math.max(0, display.length - viewport);
  const scroll = Math.min(Math.max(0, state.scroll), maxScroll);
  const end = Math.max(0, display.length - scroll);
  const start = Math.max(0, end - viewport);
  for (let r = 0; r < end - start; r += 1) lines[r] = truncateVisible(display[start + r], cols);

  // --- Sélection souris : vidéo inverse sur les lignes wrappées choisies.
  const rowMap = rowMapAll.slice(start, end);
  // Les folds sont indexés en lignes de vue (pas en lignes du transcript) : un
  // clic donne une ligne d'écran, il faut retirer le décalage du défilement.
  const foldRows = new Map<number, { id: string; folded: boolean }>();
  for (const [row, fold] of foldRowsAll) {
    if (row >= start && row < end) foldRows.set(row - start, fold);
  }
  if (selection) {
    const { a, b } = selectionBounds(selection);
    for (let r = 0; r < rowMap.length; r += 1) {
      const line = rowMap[r];
      if (line < a.row || line > b.row) continue;
      const from = line === a.row ? a.col : 0;
      const to = line === b.row ? b.col + 1 : Number.MAX_SAFE_INTEGER;
      lines[r] = highlightSpan(lines[r], from, to);
    }
  }

  // --- Palette, juste au-dessus de la saisie. La largeur decide de ce qu'on
  // montre : nom seul quand la place manque, nom + description sinon. Une
  // description coupee au bord droit ne sert a rien.
  let paletteFirst = 0;
  if (palette.count > 0 && items) {
    const selected = Math.min(state.selected, items.length - 1);
    paletteFirst = paletteWindow(items.length, palette.count, selected);
    const visibleItems = items.slice(paletteFirst, paletteFirst + palette.count);
    const widest = Math.max(...visibleItems.map((it) => visibleLength(it.name)), 10);
    const nameW = Math.min(widest, Math.max(10, Math.floor(cols / 2)));
    const room = cols - nameW - 4; // fleche de selection + espaces
    for (let i = 0; i < palette.count; i += 1) {
      const index = paletteFirst + i;
      const item = items[index];
      if (!item) break;
      const arrow = index === selected ? paint(C.accent, '\u203A ') : '  ';
      const name = padVisible(item.name, nameW);
      const label = index === selected ? name : paint(C.muted, name);
      const desc =
        room >= 12
          ? ` ${index === selected ? paint(C.muted, truncateVisible(item.description, room)) : paint(C.faint, truncateVisible(item.description, room))}`
          : '';
      lines[palette.top + i - 1] = padVisible(`${arrow}${label}${desc}`, cols);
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
  // premier segment (le mode) en accent, séparateurs en hairline. On empile les
  // segments dans l'ordre de priorite et on s'arrete au premier qui ne tient
  // pas : coupe au bord droit, il serait illisible de toute facon.
  const segs = [...status];
  const hasNotice = state.notice !== null && Date.now() < state.notice.until;
  if (hasNotice) segs.push(state.notice!.text);
  const sep = paint(C.faint, ' \u00B7 ');
  let seg = '';
  for (let i = 0; i < segs.length; i += 1) {
    const accent = i === 0 || (hasNotice && i === segs.length - 1);
    const piece = paint(accent ? C.accent : C.muted, segs[i]);
    const candidate = seg === '' ? piece : `${seg}${sep}${piece}`;
    if (seg !== '' && visibleLength(candidate) > cols) break;
    seg = candidate;
  }
  const clipped = truncateVisible(seg, cols);
  const pad = ' '.repeat(Math.max(0, cols - visibleLength(clipped)));
  lines[rows - 1] = `${ESC}${C.statusBg}m${clipped}${pad}${ESC}0m`;

  const cursorCol = Math.max(1, Math.min(cols, labelW + state.cursor - shift + 1));
  return {
    lines,
    cursor: { row: rows - 1, col: cursorCol },
    paletteTop: palette.top,
    paletteCount: palette.count,
    paletteFirst,
    foldRows,
    rowMap,
    scroll,
  };
}
