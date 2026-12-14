/**
 * COUCHE 10 — La TUI.
 *
 * Le REPL a une limite : une ligne de saisie et un flux qui defile. Des qu'on
 * veut savoir ou on en est (contexte, mode, modele) ou retrouver ce que l'agent
 * a fait trois tours plus tot, il faut un ecran qu'on pilote : transcript
 * defilant, palette de commandes au `/`, barre d'etat permanente.
 *
 * Repartition des roles :
 *  - `screen.ts`  : touches + ecran alternatif (aucune logique) ;
 *  - `tui-model.ts` : etat, touches, composition du cadre (pur, teste) ;
 *  - ici : le cablage avec l'agent, les commandes et les approbations.
 */

import { C, FOLD_CLOSE, FOLD_OPEN, paint, REGION_CLOSE, REGION_OPEN, REGION_REPLACE_END, sliceVisible, stripAnsi, visibleLength, wrapAnsi } from './ansi.ts';
import { dispatchCommand, COMMANDS, type CommandContext } from './commands.ts';
import { SessionStore } from '../harness/session.ts';
import { createRenderer } from './render.ts';
import { openScreen, type Key, type Screen } from './screen.ts';
import { buildFrame, initialState, paletteItems, reduce, selectionBounds, type CommandInfo, type FoldInfo, type Selection, type TuiState } from './tui-model.ts';
import type { ApprovalBridge } from './repl.ts';
import type { Agent } from '../harness/agent.ts';
import type { ApprovalRequest } from '../harness/permissions.ts';
import { estimateConversationTokens } from '../harness/tokens.ts';

type RawLine = { text: string; foldId?: string };

/**
 * Lignes brutes + leur decoupe en largeur. On ne recoupe que la queue (la
 * dernière ligne brute grandit à chaque token). Gère aussi les blocs
 * pliables : le renderer émet des lignes de contrôle FOLD_OPEN/FOLD_CLOSE
 * qu'on consomme ici pour taguer les lignes du bloc.
 */
export class Transcript {
  private raw: RawLine[] = [{ text: '' }];
  private wrapped: string[] = [''];
  /** Index dans `wrapped` du début de chaque raw line. */
  private wrapOfRaw: number[] = [0];
  private foldsRaw: { id: string; fromRaw: number; toRaw: number }[] = [];
  private openFolds: { id: string; startRaw: number }[] = [];
  private fullRebuild = true;
  width: number;

  constructor(width: number) {
    this.width = width;
  }

  lines(): string[] {
    this.rebuildIfNeeded();
    return this.wrapped;
  }

  /** Lignes wrappées + folds (index wrapped, `to` exclusif). */
  view(): { lines: string[]; folds: FoldInfo[] } {
    this.rebuildIfNeeded();
    const folds: FoldInfo[] = [];
    for (const f of this.foldsRaw) {
      folds.push({ id: f.id, from: this.wrapOfRaw[f.fromRaw] ?? 0, to: this.wrapOfRaw[f.toRaw] ?? this.wrapped.length });
    }
    // Un fold jamais fermé (crash mid-stream) s'étend jusqu'à la fin.
    for (const f of this.openFolds) {
      folds.push({ id: f.id, from: this.wrapOfRaw[f.startRaw] ?? this.wrapped.length, to: this.wrapped.length });
    }
    return { lines: this.wrapped, folds };
  }

  /** Région remplaçable en cours (réponse textuelle du tour). */
  private regionStart: number | null = null;
  private replaceFrom: number | null = null;
  private regions: { fromRaw: number; toRaw: number }[] = [];

  write(text: string): void {
    const last = this.raw[this.raw.length - 1];
    const parts = `${last.text}${text}`.split('\n');
    for (let i = 0; i < parts.length; i += 1) {
      // Un part peut embarquer des marqueurs de contrôle n'importe où
      // (ex: "texte\u0002r\u0002") : on découpe, le texte reste, le marqueur agit.
      const segments = this.splitCtrl(parts[i]);
      let headDone = false;
      for (const seg of segments) {
        const c0 = seg[0];
        const isCtrl = seg !== '' && (c0 === FOLD_OPEN || c0 === FOLD_CLOSE || c0 === REGION_OPEN || c0 === REGION_CLOSE || c0 === REGION_REPLACE_END);
        if (isCtrl) {
          if (i === 0 && !headDone) {
            this.raw[this.raw.length - 1] = { text: '', foldId: last.foldId };
            this.rewrapFrom(this.raw.length - 1);
            headDone = true;
          }
          this.applyCtrl(seg);
          continue;
        }
        const foldId = this.openFolds.length > 0 ? this.openFolds[this.openFolds.length - 1].id : undefined;
        if (i === 0 && !headDone) {
          this.raw[this.raw.length - 1] = { text: seg, foldId: last.foldId ?? foldId };
          this.rewrapFrom(this.raw.length - 1);
          headDone = true;
        } else {
          // Même vide : c'est une ligne vide légitime (entre deux \n).
          this.raw.push({ text: seg, foldId });
          this.wrapOfRaw.push(this.wrapped.length);
          this.wrapped.push(...wrapAnsi(seg, this.width));
        }
      }
    }
  }

  /**
   * Découpe une ligne en segments texte / marqueurs de contrôle. Un marqueur
   * de fold est FOLD_OPEN/FOLD_CLOSE + id + le même délimiteur ; une région
   * est un caractère seul (REGION_OPEN/CLOSE/REPLACE_END).
   */
  private splitCtrl(part: string): string[] {
    if (part === '') return [''];
    const out: string[] = [];
    let buf = '';
    for (let i = 0; i < part.length; i += 1) {
      const ch = part[i];
      if (ch === FOLD_OPEN || ch === FOLD_CLOSE) {
        const end = part.indexOf(ch, i + 1);
        if (end > i + 1) {
          if (buf) {
            out.push(buf);
            buf = '';
          }
          out.push(part.slice(i, end + 1));
          i = end;
          continue;
        }
      }
      if (ch === REGION_OPEN || ch === REGION_CLOSE || ch === REGION_REPLACE_END) {
        if (buf) {
          out.push(buf);
          buf = '';
        }
        out.push(ch);
        continue;
      }
      buf += ch;
    }
    if (buf) out.push(buf);
    return out;
  }

  /** Traite un marqueur de contrôle extrait d'une ligne. */
  private applyCtrl(seg: string): void {
    if (seg === REGION_OPEN) {
      this.regionStart = this.raw.length;
      return;
    }
    if (seg === REGION_CLOSE) {
      if (this.regionStart !== null) {
        this.regions.push({ fromRaw: this.regionStart, toRaw: this.raw.length });
        this.replaceFrom = this.raw.length;
        this.regionStart = null;
      }
      return;
    }
    if (seg === REGION_REPLACE_END) {
      this.applyReplace();
      return;
    }
    const open = seg.startsWith(FOLD_OPEN) ? seg.slice(1, -1) : null;
    const close = seg.startsWith(FOLD_CLOSE) ? seg.slice(1, -1) : null;
    if (open) {
      this.openFolds.push({ id: open, startRaw: this.raw.length });
      return;
    }
    if (close) {
      const f = this.openFolds.pop();
      if (f) this.foldsRaw.push({ id: f.id, fromRaw: f.startRaw, toRaw: this.raw.length });
    }
  }

  /** Remplace la région d'origine par le bloc de remplacement (markdown). */
  private applyReplace(): void {
    if (this.replaceFrom === null || this.regions.length === 0) return;
    const region = this.regions[this.regions.length - 1];
    const from = this.replaceFrom;
    if (from >= this.raw.length) {
      this.replaceFrom = null;
      return;
    }
    const repl = this.raw.splice(from, this.raw.length - from);
    const removed = region.toRaw - region.fromRaw;
    this.raw.splice(region.fromRaw, removed, ...repl);
    const delta = repl.length - removed;
    for (const f of this.foldsRaw) {
      if (f.fromRaw >= region.toRaw) {
        f.fromRaw += delta;
        f.toRaw += delta;
      } else if (f.toRaw > region.fromRaw) {
        // Le fold chevauche la région remplacée : on le tronque avant.
        f.toRaw = region.fromRaw;
      }
    }
    for (const f of this.openFolds) {
      if (f.startRaw >= region.toRaw) f.startRaw += delta;
      else if (f.startRaw > region.fromRaw) f.startRaw = region.fromRaw;
    }
    this.replaceFrom = null;
    this.fullRebuild = true;
  }

  /**
   * Texte de la sélection, au caractère : chaque ligne de la vue est découpée
   * en colonnes visibles entre l'ancre et le curseur. C'est ce que l'utilisateur
   * a entouré à la souris, pas les lignes logiques qui le contiennent.
   */
  selectionText(sel: Selection): { text: string; rows: number } {
    this.rebuildIfNeeded();
    const { a, b } = selectionBounds(sel);
    const out: string[] = [];
    for (let row = a.row; row <= b.row && row < this.wrapped.length; row += 1) {
      const line = this.wrapped[row];
      const len = visibleLength(line);
      const start = row === a.row ? Math.min(a.col, len) : 0;
      const end = row === b.row ? Math.min(Math.max(b.col + 1, start), len) : len;
      out.push(stripAnsi(sliceVisible(line, start, end)));
    }
    return { text: out.join('\n'), rows: out.length };
  }

  setWidth(width: number): void {
    this.width = width;
    this.fullRebuild = true;
  }

  clear(): void {
    this.raw = [{ text: '' }];
    this.wrapped = [''];
    this.wrapOfRaw = [0];
    this.foldsRaw = [];
    this.openFolds = [];
    this.fullRebuild = true;
  }

  private rewrapFrom(rawIndex: number): void {
    this.wrapped.length = this.wrapOfRaw[rawIndex];
    this.wrapped.push(...wrapAnsi(this.raw[rawIndex].text, this.width));
  }

  private rebuildIfNeeded(): void {
    if (!this.fullRebuild) return;
    this.fullRebuild = false;
    this.wrapped = [];
    this.wrapOfRaw = [];
    for (const r of this.raw) {
      this.wrapOfRaw.push(this.wrapped.length);
      this.wrapped.push(...wrapAnsi(r.text, this.width));
    }
  }
}

export type TuiOptions = {
  agent: Agent;
  commandCtx: Omit<CommandContext, 'agent'>;
  approvalBridge: ApprovalBridge;
  initialPrompt?: string;
  banner?: string;
  showReasoning?: boolean;
  /** Detourne les diagnostics de l'agent (retry...) vers le transcript. */
  logTarget?: { sink: ((text: string) => void) | null };
  /** Injectable pour les tests ; par defaut, le vrai terminal. */
  screen?: Screen;
};

const COMMAND_INFOS: CommandInfo[] = Object.entries(COMMANDS).map(([name, handler]) => ({
  name,
  description: handler.description,
}));

export async function startTui(opts: TuiOptions): Promise<void> {
  const { agent, approvalBridge } = opts;
  const ctx: CommandContext = { ...opts.commandCtx, agent };
  const screen = opts.screen ?? openScreen();
  // Une colonne de marge : ecrire sur la derniere colonne fait defiler certains
  // terminaux, ce qui decalerait tout le cadre.
  const width = () => Math.max(20, screen.cols - 1);
  const transcript = new Transcript(width());
  let state: TuiState = initialState();

  // Le renderer ne connait pas la TUI : il ecrit dans un flux, on lui en donne
  // un qui empile des lignes.
  const sink = {
    isTTY: false,
    write: (chunk: string) => {
      const before = transcript.lines().length;
      transcript.write(String(chunk));
      keepViewport(before);
      requestFrame();
      return true;
    },
  } as unknown as NodeJS.WriteStream;

  const renderer = createRenderer({
    out: sink,
    color: true,
    showReasoning: opts.showReasoning,
  });

  let current: AbortController | null = null;
  let paletteTop = screen.rows - 1;
  let paletteCount = 0;
  let paletteFirst = 0;
  let foldRows: Map<number, { id: string; folded: boolean }> = new Map();
  let rowMap: number[] = [];
  let sessionItems: CommandInfo[] = [];
  let pendingApproval: ((ok: boolean) => void) | null = null;
  let frameTimer: ReturnType<typeof setTimeout> | null = null;
  let closed = false;
  let resolveClosed: () => void = () => {};
  const finished = new Promise<void>((resolve) => {
    resolveClosed = resolve;
  });

  /** Si on lit le passe, l'arrivee de nouvelles lignes ne doit pas bouger la vue. */
  function keepViewport(before: number) {
    const added = transcript.lines().length - before;
    if (added > 0 && state.scroll > 0) state.scroll += added;
  }

  async function loadSessionItems(): Promise<void> {
    try {
      const infos = await SessionStore.inspect(ctx.sessionDir);
      sessionItems = infos.map((s) => ({
        name: `/resume ${s.id}`,
        description: `${s.createdAt.slice(5, 16).replace('T', ' ')} · ${s.messages} msg · ${(s.bytes / 1024).toFixed(0)} Ko · ${s.firstUser ?? ''}`.slice(0, 90),
      }));
    } catch {
      sessionItems = [];
    }
  }

  /** Palette contextuelle : /resume propose les sessions, sinon les commandes. */
  function currentItems(input: string): CommandInfo[] | null {
    if (input.startsWith('/resume')) {
      const q = input.toLowerCase();
      const items = sessionItems.filter((s) => s.name.toLowerCase().startsWith(q));
      return items.length > 0 ? items : null;
    }
    return paletteItems(input, COMMAND_INFOS);
  }

  function statusText(): string[] {
    const used = estimateConversationTokens(agent.messages);
    const budget = Math.max(1, ctx.contextBudget);
    const filled = Math.round(Math.min(1, used / budget) * 6);
    const bar = `${'\u2588'.repeat(filled)}${'\u2591'.repeat(6 - filled)}`;
    const parts = [
      ctx.policy.mode,
      `${ctx.provider}/${ctx.model}`,
      `contexte ~${used}/${budget} ${bar}`,
      ctx.sessionRef.current ? `session ${ctx.sessionRef.current.id.slice(0, 8)}` : 'sans session',
    ];
    if (state.busy) parts.push('génération\u2026');
    if (state.scroll > 0) parts.push(`\u2191 ${state.scroll}`);
    return parts;
  }

  function render() {
    if (closed) return;
    const view = transcript.view();
    const items = currentItems(state.input);
    const frame = buildFrame({
      transcript: view.lines,
      folds: view.folds,
      selection: state.selection,
      state,
      status: statusText(),
      items,
      cols: width(),
      rows: screen.rows,
    });
    paletteTop = frame.paletteTop;
    paletteCount = frame.paletteCount;
    paletteFirst = frame.paletteFirst;
    foldRows = frame.foldRows;
    rowMap = frame.rowMap;
    // Le rafraîchissement est le seul endroit qui connaît la hauteur réelle du
    // transcript : on y recale `scroll`. Sans ça, une molette trop généreuse
    // laisse un décalage fantôme qu'il faut « user » à coups de PageDown.
    state.scroll = frame.scroll;
    screen.draw(frame.lines, frame.cursor);
  }

  function requestFrame() {
    if (closed || frameTimer) return;
    // ~60 fps : un flux de tokens ne doit pas saturer le terminal.
    frameTimer = setTimeout(() => {
      frameTimer = null;
      render();
    }, 16);
  }

  async function runAgent(input: string) {
    current = new AbortController();
    state.busy = true;
    requestFrame();
    try {
      for await (const event of agent.send(input, { signal: current.signal })) {
        renderer.handle(event);
        if (event.type === 'done' && event.stopReason !== 'completed') {
          renderer.handle({ type: 'notice', level: 'info', text: `arret: ${event.stopReason}` });
        }
      }
    } catch (err) {
      renderer.handle({ type: 'notice', level: 'error', text: (err as Error).message });
    } finally {
      current = null;
      state.busy = false;
      requestFrame();
    }
  }

  async function runCommand(line: string) {
    const result = await dispatchCommand(line, ctx);
    if (!result) {
      renderer.handle({ type: 'notice', level: 'warn', text: `commande inconnue: ${line.split(/\s+/)[0]}` });
      return;
    }
    if (result.render) transcript.write(`${result.render}\n`);
    if (line.startsWith('/sessions') || line.startsWith('/resume')) await loadSessionItems();
    requestFrame();
    if (result.exit) shutdown();
  }

  function submit(raw: string) {
    const text = raw.trim();
    state.input = '';
    state.cursor = 0;
    state.selected = 0;
    state.scroll = 0;

    if (pendingApproval) {
      const approve = pendingApproval;
      pendingApproval = null;
      state.promptLabel = '\u203A ';
      approve(/^(o|oui|y|yes)$/i.test(text));
      requestFrame();
      return;
    }

    if (!text) return;
    state.history.push(text);
    state.historyIndex = -1;
    transcript.write(`${paint(C.accent, '\u203A ')}${paint(C.dim, text)}\n`);
    state.scroll = 0;
    if (text.startsWith('/')) void runCommand(text);
    else void runAgent(text);
  }

  function handleKey(key: Key) {
    const page = Math.max(1, paletteTop - 1);
    const result = reduce(state, key, {
      commands: COMMAND_INFOS,
      page,
      paletteTop,
      paletteCount,
      paletteFirst,
      foldRows,
      rowMap,
      resolveItems: currentItems,
    });
    state = result.state;

    switch (result.action?.kind) {
      case 'submit':
        submit(result.action.text);
        return;
      case 'exit':
        shutdown();
        return;
      case 'abort':
        if (state.busy && current) {
          current.abort();
        } else if (state.input) {
          state.input = '';
          state.cursor = 0;
        } else {
          shutdown();
        }
        return;
      case 'clear':
        transcript.clear();
        state.scroll = 0;
        return;
      case 'copy': {
        // Sélection souris terminée : copie au CARACTERE (l'ancre et le
        // curseur portent une colonne, pas une ligne). Le feedback va dans la
        // barre d'état (notice), jamais dans le transcript.
        const sel = state.selection;
        if (sel) {
          const { text, rows } = transcript.selectionText(sel);
          if (text !== '') screen.setClipboard(text);
          const chars = text.replace(/\n/g, ' ').length;
          state.notice = { text: `copié ${rows} ligne(s) · ${chars} car. → presse-papiers`, until: Date.now() + 2500 };
          // La notice expire d'elle-même : sans ce réveil elle resterait dans
          // la barre d'état jusqu'à la prochaine touche.
          setTimeout(requestFrame, 2600).unref();
        }
        requestFrame();
        return;
      }
      default:
        return;
    }
  }

  function shutdown() {
    if (closed) return;
    closed = true;
    if (frameTimer) clearTimeout(frameTimer);
    frameTimer = null;
    current?.abort();
    current = null;
    screen.close();
    resolveClosed();
  }

  approvalBridge.handler = (req: ApprovalRequest) =>
    new Promise<boolean>((resolve) => {
      const detail = req.danger ? ` [${req.danger}]` : '';
      state.promptLabel = `autoriser ${req.tool}${detail} ? (o/N) `;
      state.input = '';
      state.cursor = 0;
      pendingApproval = (ok) => resolve(ok);
      requestFrame();
    });

  screen.onKeys((keys) => {
    for (const key of keys) {
      if (closed) return;
      handleKey(key);
    }
    requestFrame();
  });

  screen.onResize(() => {
    transcript.setWidth(width());
    state.scroll = 0;
    render();
  });

  if (opts.logTarget) {
    opts.logTarget.sink = (text: string) => {
      transcript.write(text);
      requestFrame();
    };
  }

  if (opts.banner) transcript.write(opts.banner);
  transcript.write(
    `${paint(C.dim, 'Entrée envoie · / ouvre les commandes · Ctrl+C interrompt · glisser = copie · Ctrl+Shift+V colle')}\n`,
  );
  await loadSessionItems();
  render();

  if (opts.initialPrompt?.trim()) await runAgent(opts.initialPrompt.trim());

  await finished;
}
