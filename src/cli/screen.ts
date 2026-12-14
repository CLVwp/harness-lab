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

import { appendFileSync } from 'node:fs';
import { spawn } from 'node:child_process';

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

/** Une sequence reconnue : la touche, et le nombre d'octets qu'elle occupe. */
type Match = { key: Key; length: number };

/**
 * Une queue de chunk peut-elle encore devenir une sequence ? `ESC` seul (touche
 * Echap ou debut de sequence), `ESC[` + parametres, `ESC[M` + 0..2 octets.
 * Tout le reste est du texte : une touche Echap suivie de frappe.
 */
function canComplete(tail: string): boolean {
  if (tail === '\u001B') return true;
  if (/^\u001B\[[0-9;<=>?]*$/.test(tail)) return true;
  return /^\u001B\[M[\s\S]{0,2}$/.test(tail);
}

/**
 * Traduit une marque de souris en touche. `released` vient de l'encodage SGR
 * (finale `m`) ; en X10 c'est le numero de bouton 3 qui signale le relachement.
 */
function mouseKey(button: number, x: number, y: number, released: boolean): Key {
  if ((button & 64) !== 0) return { name: 'wheel', direction: (button & 1) === 0 ? 'up' : 'down' };
  // Bit 5 (32) = deplacement bouton enfonce : drag, quel que soit le bouton
  // (certains terminaux envoient 35 = 32+3, d'ou le test du bit seul).
  if ((button & 32) !== 0) return { name: 'drag', x, y };
  if (released || (button & 3) === 3) return { name: 'mouseup', x, y };
  if ((button & 3) === 0) return { name: 'click', x, y };
  return { name: 'other' };
}

/**
 * Decoupe un morceau de stdin en touches. `final` = on est a la fin du flux :
 * ce qui reste est tranche (une touche Echap seule devient Echap) au lieu
 * d'etre garde.
 *
 * `rest` est la queue incomplete. C'est la correction du bug « du texte bizarre
 * apparait dans la saisie » : un evenement souris coupe entre deux `data`
 * etait lu comme Echap + les octets restants en clair.
 */
function parseChunk(chunk: string, final: boolean): { keys: Key[]; rest: string } {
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
      // La souris et le collage passent avant le CSI generique : leurs
      // enveloppes ressemblent a des sequences de touche.
      const seq = matchMouse(chunk, i) ?? matchX10Mouse(chunk, i) ?? matchPaste(chunk, i) ?? matchCsi(chunk, i);
      if (seq) {
        flush();
        if (!(seq.key.name === 'char' && seq.key.text === '')) keys.push(seq.key);
        i += seq.length;
        continue;
      }
      const tail = chunk.slice(i);
      if (!final && canComplete(tail)) {
        flush();
        return { keys, rest: tail };
      }
      flush();
      if (tail.length > 1 && /^\u001B[\[\]]/.test(tail)) {
        // Sequence tronquee : on la jette. Jamais dans la ligne de saisie.
        return { keys, rest: '' };
      }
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
  return { keys, rest: '' };
}

export type KeyParser = {
  /** Touches completes de ce morceau ; la queue incomplete attend le suivant. */
  feed(chunk: string): Key[];
  /** Tranche la queue en attente (apres un court delai) : `ESC` = Echap. */
  flush(): Key[];
  /** Vrai si des octets attendent la suite d'une sequence. */
  pending(): boolean;
};

/**
 * Parseur avec memoire. Un terminal n'envoie pas forcement une sequence d'un
 * seul tenant : souris, fleches et collage arrivent parfois coupes, et parfois
 * avec un trou de plusieurs dizaines de millisecondes au milieu (ConPTY).
 * Sans ce tampon, chaque moitie etait interpretee comme du texte tape.
 *
 * Quand une sequence reste tronquee (la fin n'arrive jamais), on ne la tape
 * pas : on « avale » les octets qui suivent jusqu'a l'octet final du CSI. Un
 * demi-evenement souris ne doit jamais finir dans la ligne de saisie.
 */
export function createKeyParser(): KeyParser {
  let held = '';
  let swallow = false;

  /** Mange la fin d'une sequence dont on a deja jete le debut. */
  const eatContinuation = (chunk: string): string => {
    let i = 0;
    while (i < chunk.length && /[0-9;<=>?]/.test(chunk[i])) i += 1;
    if (i < chunk.length && /[@-~]/.test(chunk[i])) {
      swallow = false; // octet final : la sequence est terminee
      return chunk.slice(i + 1);
    }
    if (i === 0) swallow = false; // ce n'est pas une suite : c'est de la frappe
    return chunk.slice(i);
  };

  return {
    feed(chunk) {
      let rest = chunk;
      if (swallow && rest !== '') rest = eatContinuation(rest);
      const parsed = parseChunk(held + rest, false);
      held = parsed.rest;
      return parsed.keys;
    },
    flush() {
      if (held === '') return [];
      const tail = held;
      held = '';
      if (tail === '\u001B') return [{ name: 'escape' }];
      // Sequence tronquee : on l'abandonne ET on avale sa fin quand elle
      // arrivera, au lieu de la laisser s'ecrire dans la saisie.
      swallow = true;
      return [];
    },
    pending() {
      return held !== '';
    },
  };
}

/** Version sans memoire : `chunk` contient des touches completes. */
export function parseKeys(chunk: string): Key[] {
  return parseChunk(chunk, true).keys;
}

function matchMouse(chunk: string, i: number): Match | null {
  if (!chunk.startsWith(`${ESC}<`, i)) return null;
  const m = /^\u001B\[<(\d+);(\d+);(\d+)([Mm])/.exec(chunk.slice(i));
  if (!m) return null;
  return {
    key: mouseKey(Number(m[1]), Number(m[2]), Number(m[3]), m[4] === 'm'),
    length: m[0].length,
  };
}

/**
 * Encodage X10 (`ESC[M` + 3 octets) : celui qu'envoient encore les terminaux
 * qui ne comprennent pas `?1006h` (conhost, cmd, PowerShell). Sans lui, les
 * trois octets de coordonnees partaient en clair dans la ligne de saisie.
 */
function matchX10Mouse(chunk: string, i: number): Match | null {
  if (!chunk.startsWith(`${ESC}M`, i) || chunk.length < i + 6) return null;
  const button = chunk.charCodeAt(i + 3) - 32;
  const x = chunk.charCodeAt(i + 4) - 32;
  const y = chunk.charCodeAt(i + 5) - 32;
  if (button < 0 || x < 0 || y < 0) return null;
  return { key: mouseKey(button, x, y, false), length: 6 };
}

/**
 * CSI quelconque : `ESC[` + parametres + un octet final `@`..`~`. La sequence
 * est TOUJOURS consommee en entier, meme inconnue : laisser des octets derriere
 * revient a les taper dans la saisie.
 */
function matchCsi(chunk: string, i: number): Match | null {
  // `ESC[M` sans ses 3 octets est une souris X10 inaboutie : on attend la
  // suite plutot que d'avaler le prefixe et de laisser filer les coordonnees.
  if (chunk.startsWith(`${ESC}M`, i)) return null;
  const m = /^\u001B\[([0-9;<=>?]*)([@-~])/.exec(chunk.slice(i));
  if (!m) return null;
  const key: Key = CSI_KEYS[`${m[1]}${m[2]}`] ?? CSI_KEYS[m[2]] ?? { name: 'other' };
  return { key, length: m[0].length };
}

function matchPaste(chunk: string, i: number): Match | null {
  if (!chunk.startsWith(`${ESC}200~`, i)) return null;
  const end = chunk.indexOf(`${ESC}201~`, i);
  const raw = end < 0 ? chunk.slice(i + 6) : chunk.slice(i + 6, end);
  // Une ligne de saisie est une seule ligne : un collage multiligne y mettrait
  // des \n et casserait le cadre.
  const text = raw.replace(/\r\n?|\n/g, ' ');
  const length = end < 0 ? chunk.length - i : end + 6 - i;
  return { key: { name: 'char', text }, length };
}

/**
 * Le terminal sait-il ecrire dans le presse-papiers via OSC 52 ? Envoyer la
 * sequence a un terminal qui ne la connait pas (conhost) l'affiche en clair au
 * lieu de copier : mieux vaut n'envoyer que le strict necessaire.
 */
export function osc52Supported(env: NodeJS.ProcessEnv = process.env, platform = process.platform): boolean {
  if (env.TMUX || env.STY) return true;
  if (env.WT_SESSION) return true; // Windows Terminal
  if (env.TERM_PROGRAM) return true; // VS Code, iTerm2, WezTerm, Hyper...
  if (/kitty|wezterm|alacritty|foot|contour|ghostty/i.test(env.TERM ?? '')) return true;
  // Ailleurs, c'est la seule voie disponible : on tente.
  return platform !== 'win32';
}

/** Outil systeme qui ecrit dans le presse-papiers, independamment du terminal. */
function copyToSystemClipboard(text: string): void {
  const tool = process.platform === 'win32' ? 'clip' : process.platform === 'darwin' ? 'pbcopy' : null;
  if (!tool) return;
  try {
    const child = spawn(tool, [], { stdio: ['pipe', 'ignore', 'ignore'], windowsHide: true });
    // Pas d'outil : OSC 52 reste la voie, on ne casse pas la copie pour ca.
    child.on('error', () => {});
    child.stdin.on('error', () => {});
    child.stdin.end(text, 'utf8');
    child.unref();
  } catch {
    // idem
  }
}

export type Screen = {  readonly cols: number;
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
  /** Dernier cadre peint : comparer évite de repeindre tout l'écran. */
  let prev: string[] = [];
  /** Releve de la queue incomplete du parseur de touches. */
  let flushTimer: ReturnType<typeof setTimeout> | null = null;
  const wasRaw = Boolean(stdin.isRaw);

  // Ecran alternatif + souris + bracketed paste (2004). Le suivi 1002 est
  // celui qui compte : 1000 ne signale que press/release, donc le glisser
  // n'arrivait JAMAIS et la sélection souris était morte (le test la voyait
  // passer parce qu'il fabriquait les touches à la main). 1006 = coordonnées
  // SGR ; sans 2004, Ctrl+Shift+V colle caractère par caractère et chaque
  // retour à la ligne déclenche Entrée.
  stdout.write(`${ESC}?1049h${ESC}?25l${ESC}?1002h${ESC}?1006h${ESC}?2004h${ESC}2J`);
  stdin.setRawMode?.(true);
  stdin.resume();

  // Filet de securite : si le process meurt ailleurs (erreur non geree,
  // Ctrl+C hors mode brut), on rend le terminal utilisable. Un shell casse
  // laisse bien plus de degats qu'un cadre mal peint.
  const restore = () => {
    if (closed) return;
    closed = true;
    stdout.write(`${ESC}?2004l${ESC}?1006l${ESC}?1002l${ESC}?25h${ESC}0m${ESC}?1049l`);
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
      // Peinture differentielle : reecrire les `rows` lignes a chaque frame (60
      // fois par seconde pendant un flux de tokens) fait clignoter le terminal.
      // On n'adresse que les lignes qui ont vraiment change.
      let out = '';
      for (let i = 0; i < lines.length && i < rows; i += 1) {
        if (prev[i] === lines[i]) continue;
        // Adressage explicite : ecrire `rows` lignes en flux ferait defiler
        // l'ecran d'une ligne a chaque rafraichissement.
        out += `${ESC}${i + 1};1H${lines[i]}${ESC}K`;
      }
      prev = lines.slice();
      out += cursor
        ? `${ESC}${Math.min(Math.max(1, cursor.row), rows)};${Math.min(Math.max(1, cursor.col), cols)}H${ESC}?25h`
        : `${ESC}?25l`;
      stdout.write(out);
    },

    onKeys(handler) {
      stdin.setEncoding('utf8');
      const parser = createKeyParser();
      const emit = (keys: Key[]) => {
        if (keys.length > 0) handler(keys);
      };
      // HARNESS_KEYS_LOG=<fichier> : trace les octets bruts recus. C'est le
      // seul moyen de savoir ce qu'un terminal exotique envoie vraiment quand
      // une sequence passe encore au travers.
      const keyLog = process.env.HARNESS_KEYS_LOG;
      stdin.on('data', (chunk: string) => {
        if (keyLog) appendFileSync(keyLog, `${JSON.stringify(chunk)}
`);
        emit(parser.feed(chunk));
        if (flushTimer) clearTimeout(flushTimer);
        flushTimer = null;
        if (parser.pending()) {
          // ConPTY peut livrer une sequence en deux morceaux separes par des
          // dizaines de ms : on laisse 100 ms avant de trancher. Apres ca,
          // c'est la touche Echap seule, ou une sequence a abandonner.
          flushTimer = setTimeout(() => {
            flushTimer = null;
            emit(parser.flush());
          }, 100);
          flushTimer.unref?.();
        }
      });
    },

    onResize(handler) {
      stdout.on('resize', () => {
        ({ cols, rows } = size());
        // Le terminal a recoupé son contenu dans son coin : plus rien n'est sûr.
        prev = [];
        handler();
      });
    },

    setClipboard(text) {
      if (closed) return;
      // OSC 52 : le terminal ecrit dans le presse-papiers (base64). Ce n'est PAS
      // universel (conhost, cmd, PowerShell historique l'ignorent) : d'ou le
      // passage aussi par l'outil systeme, sinon « ca ne copie pas » depend de
      // la machine de l'utilisateur.
      if (osc52Supported()) {
        const b64 = Buffer.from(text, 'utf8').toString('base64');
        stdout.write(`${ESC}]52;c;${b64}${ESC}\\`);
      }
      copyToSystemClipboard(text);
    },

    close() {
      if (closed) return;
      if (flushTimer) clearTimeout(flushTimer);
      flushTimer = null;
      restore();
      stdin.pause();
      stdout.removeAllListeners('resize');
      stdin.removeAllListeners('data');
      process.removeListener('exit', restore);
    },
  };
}
