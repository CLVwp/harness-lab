/**
 * COUCHE 10 — Le terminal, en bas niveau.
 *
 * Deux choses seulement, et elles sont indissociables :
 *  - traduire les octets de stdin en touches (fleches, PageUp, clic, molette) ;
 *  - piloter l'ecran alternatif et savoir ecrire une ligne a une position
 *    precise (le reste du TUI raisonne en lignes, pas en flux).
 *
 * Le mode brut (`setRawMode`) est ce qui permet de recevoir une touche a la
 * fois au lieu d'attendre un retour a la ligne ; c'est aussi ce qui rend
 * obligatoire de rendre la main proprement (`close`), sinon le shell de
 * l'utilisateur reste casse apres un Ctrl+C.
 */

const ESC = '\u001B[';

export type Key =
  | { name: 'char'; text: string }
  | { name: 'enter' }
  | { name: 'backspace' }
  | { name: 'delete' }
  | { name: 'tab' }
  | { name: 'up' }
  | { name: 'down' }
  | { name: 'left' }
  | { name: 'right' }
  | { name: 'home' }
  | { name: 'end' }
  | { name: 'pgup' }
  | { name: 'pgdn' }
  | { name: 'escape' }
  | { name: 'ctrl-a' }
  | { name: 'ctrl-c' }
  | { name: 'ctrl-d' }
  | { name: 'ctrl-e' }
  | { name: 'ctrl-l' }
  | { name: 'ctrl-u' }
  | { name: 'ctrl-w' }
  | { name: 'click'; x: number; y: number }
  | { name: 'drag'; x: number; y: number }
  | { name: 'mouseup'; x: number; y: number }
  | { name: 'wheel'; direction: 'up' | 'down' }
  | { name: 'other' };

const CONTROLS: Record<number, Key> = {
  1: { name: 'ctrl-a' },
  3: { name: 'ctrl-c' },
  4: { name: 'ctrl-d' },
  5: { name: 'ctrl-e' },
  12: { name: 'ctrl-l' },
  21: { name: 'ctrl-u' },
  23: { name: 'ctrl-w' },
};

/** Sequences CSI -> touche complete (objets Key, pas juste le nom). */
const CSI_KEYS: Record<string, Key> = {
  A: { name: 'up' },
  B: { name: 'down' },
  C: { name: 'right' },
  D: { name: 'left' },
  H: { name: 'home' },
  F: { name: 'end' },
  '1~': { name: 'home' },
  '4~': { name: 'end' },
  '7~': { name: 'home' },
  '8~': { name: 'end' },
  '3~': { name: 'delete' },
  '5~': { name: 'pgup' },
  '6~': { name: 'pgdn' },
};

/** Decoupe un morceau de stdin en touches. Un chunk peut en contenir plusieurs. */
export function parseKeys(chunk: string): Key[] {
  const keys: Key[] = [];
  let text = '';
  const flush = () => {
    if (text) {
      keys.push({ name: 'char', text });
      text = '';
    }
  };

  for (let i = 0; i < chunk.length; ) {
    const ch = chunk[i];

    if (ch === '\u001B') {
      // Le collage passe avant le CSI generique : l'enveloppe de paste
      // ressemble a une sequence de touche.
      const seq = matchMouse(chunk, i) ?? matchPaste(chunk, i) ?? matchCsi(chunk, i);
      if (seq) {
        flush();
        keys.push(seq.key);
        i += seq.length;
        continue;
      }
      flush();
      keys.push({ name: 'escape' });
      i += 1;
      continue;
    }

    if (ch === '\r' || ch === '\n') {
      flush();
      keys.push({ name: 'enter' });
      i += 1;
      continue;
    }
    if (ch === '\u007F' || ch === '\b') {
      flush();
      keys.push({ name: 'backspace' });
      i += 1;
      continue;
    }
    if (ch === '\t') {
      flush();
      keys.push({ name: 'tab' });
      i += 1;
      continue;
    }

    const code = ch.charCodeAt(0);
    if (code < 32) {
      flush();
      keys.push(CONTROLS[code] ?? { name: 'other' });
      i += 1;
      continue;
    }

    text += ch;
    i += 1;
  }

  flush();
  return keys;
}

function matchMouse(chunk: string, i: number): { key: Key; length: number } | null {
  if (!chunk.startsWith(`${ESC}<`, i)) return null;
  const m = /^\u001B\[<(\d+);(\d+);(\d+)([Mm])/.exec(chunk.slice(i));
  if (!m) return null;
  const button = Number(m[1]);
  const x = Number(m[2]);
  const y = Number(m[3]);
  const release = m[4] === 'm';
  const length = m[0].length;
  if (button === 64) return { key: { name: 'wheel', direction: 'up' }, length };
  if (button === 65) return { key: { name: 'wheel', direction: 'down' }, length };
  // Bit 3 (32) = déplacement bouton enfoncé : c'est un drag (sélection souris).
  if ((button & 32) !== 0 && (button & 3) === 0) return { key: { name: 'drag', x, y }, length };
  // Relâché (M) bouton 0 = fin de clic : après un drag, on copie la sélection.
  if (release && (button & 3) === 0) return { key: { name: 'mouseup', x, y }, length };
  if (release) return { key: { name: 'other' }, length };
  if ((button & 3) === 0) return { key: { name: 'click', x, y }, length };
  return { key: { name: 'other' }, length };
}

function matchCsi(chunk: string, i: number): { key: Key; length: number } | null {
  const m = /^\u001B\[(\d*)(?:;\d+)?([A-Za-z~])/.exec(chunk.slice(i));
  if (!m) return null;
  const key: Key = CSI_KEYS[`${m[1]}${m[2]}`] ?? CSI_KEYS[m[2]] ?? { name: 'other' };
  return { key, length: m[0].length };
}

function matchPaste(chunk: string, i: number): { key: Key; length: number } | null {
  if (!chunk.startsWith(`${ESC}200~`, i)) return null;
  const end = chunk.indexOf(`${ESC}201~`, i);
  if (end < 0) return null;
  const text = chunk.slice(i + 6, end);
  return { key: { name: 'char', text }, length: end + 6 - i };
}

export type Screen = {
  readonly cols: number;
  readonly rows: number;
  /** Peint `lines` (une par ligne, deja coupees a `cols`) et place le curseur. */
  draw(lines: string[], cursor: { row: number; col: number } | null): void;
  onKeys(handler: (keys: Key[]) => void): void;
  onResize(handler: () => void): void;
  /** Copie dans le presse-papiers du terminal via OSC 52 (base64). */
  setClipboard(text: string): void;
  close(): void;
};

export function openScreen(opts: { stdin?: NodeJS.ReadStream; stdout?: NodeJS.WriteStream } = {}): Screen {
  const stdin = opts.stdin ?? process.stdin;
  const stdout = opts.stdout ?? process.stdout;
  const size = () => ({ cols: Math.max(20, stdout.columns ?? 80), rows: Math.max(8, stdout.rows ?? 24) });
  let { cols, rows } = size();
  let closed = false;
  const wasRaw = Boolean(stdin.isRaw);

  // Ecran alternatif + souris (1000 = clics, 1006 = coordonnées SGR) +
  // bracketed paste (2004) : sans ça, Ctrl+Shift+V colle caractère par
  // caractère et les retours à la ligne déclenchent Entrée.
  stdout.write(`${ESC}?1049h${ESC}?25l${ESC}?1000h${ESC}?1006h${ESC}?2004h${ESC}2J`);
  stdin.setRawMode?.(true);
  stdin.resume();

  // Filet de securite : si le process meurt ailleurs (erreur non geree,
  // Ctrl+C hors mode brut), on rend le terminal utilisable. Un shell casse
  // laisse bien plus de degats qu'un cadre mal peint.
  const restore = () => {
    if (closed) return;
    closed = true;
    stdout.write(`${ESC}?2004l${ESC}?1006l${ESC}?1000l${ESC}?25h${ESC}0m${ESC}?1049l`);
    if (!wasRaw) stdin.setRawMode?.(false);
  };
  process.once('exit', restore);

  return {
    get cols() {
      return cols;
    },
    get rows() {
      return rows;
    },

    draw(lines, cursor) {
      if (closed) return;
      let out = '';
      for (let i = 0; i < lines.length && i < rows; i += 1) {
        // Adressage explicite : ecrire `rows` lignes en flux ferait defiler
        // l'ecran d'une ligne a chaque rafraichissement.
        out += `${ESC}${i + 1};1H${lines[i]}${ESC}K`;
      }
      out += `${ESC}0J`;
      out += cursor
        ? `${ESC}${Math.min(Math.max(1, cursor.row), rows)};${Math.min(Math.max(1, cursor.col), cols)}H${ESC}?25h`
        : `${ESC}?25l`;
      stdout.write(out);
    },

    onKeys(handler) {
      stdin.setEncoding('utf8');
      const listener = (chunk: string) => handler(parseKeys(chunk));
      stdin.on('data', listener);
    },

    onResize(handler) {
      stdout.on('resize', () => {
        ({ cols, rows } = size());
        handler();
      });
    },

    setClipboard(text) {
      if (closed) return;
      // OSC 52 : le terminal met le texte (base64) dans le presse-papiers.
      // Supporté par Windows Terminal, WezTerm, Alacritty, kitty, iTerm2...
      const b64 = Buffer.from(text, 'utf8').toString('base64');
      stdout.write(`${ESC}]52;c;${b64}${ESC}\\`);
    },

    close() {
      if (closed) return;
      restore();
      stdin.pause();
      stdout.removeAllListeners('resize');
      stdin.removeAllListeners('data');
      process.removeListener('exit', restore);
    },
  };
}
