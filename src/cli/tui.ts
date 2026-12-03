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

import { ESC, wrapAnsi } from './ansi.ts';
import { dispatchCommand, COMMANDS, type CommandContext } from './commands.ts';
import { createRenderer } from './render.ts';
import { openScreen, type Key, type Screen } from './screen.ts';
import { buildFrame, initialState, paletteItems, reduce, type CommandInfo, type TuiState } from './tui-model.ts';
import type { ApprovalBridge } from './repl.ts';
import type { Agent } from '../harness/agent.ts';
import type { ApprovalRequest } from '../harness/permissions.ts';
import { estimateConversationTokens } from '../harness/tokens.ts';

/** Lignes brutes + leur decoupe en largeur : on ne recoupe que la queue. */
export class Transcript {
  private rawLines: string[] = [''];
  private wrapped: string[] = [''];
  /** Index dans `wrapped` ou commence le rendu de la derniere ligne brute. */
  private tailStart = 0;
  width: number;

  constructor(width: number) {
    this.width = width;
  }

  lines(): string[] {
    return this.wrapped;
  }

  write(text: string): void {
    const parts = `${this.rawLines[this.rawLines.length - 1]}${text}`.split('\n');
    this.rawLines.length -= 1;
    this.wrapped.length = this.tailStart;
    for (let i = 0; i < parts.length; i += 1) {
      if (i === parts.length - 1) this.tailStart = this.wrapped.length;
      this.wrapped.push(...wrapAnsi(parts[i], this.width));
    }
    this.rawLines.push(...parts);
  }

  setWidth(width: number): void {
    this.width = width;
    this.wrapped = [];
    this.rawLines.forEach((raw, index) => {
      if (index === this.rawLines.length - 1) this.tailStart = this.wrapped.length;
      this.wrapped.push(...wrapAnsi(raw, this.width));
    });
  }

  clear(): void {
    this.rawLines = [''];
    this.wrapped = [''];
    this.tailStart = 0;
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

  function statusText(): string {
    const used = estimateConversationTokens(agent.messages);
    const budget = Math.max(1, ctx.contextBudget);
    const filled = Math.round(Math.min(1, used / budget) * 6);
    const bar = `${'\u2588'.repeat(filled)}${'\u2591'.repeat(6 - filled)}`;
    const parts = [
      ctx.policy.mode,
      `${ctx.provider}/${ctx.model}`,
      `contexte ~${used}/${budget} ${bar}`,
      ctx.session ? `session ${ctx.session.id.slice(0, 8)}` : 'sans session',
    ];
    if (state.busy) parts.push('generation... (Ctrl+C pour interrompre)');
    if (state.scroll > 0) parts.push(`\u2191 ${state.scroll}`);
    return ` ${parts.join('  \u00b7  ')} `;
  }

  function render() {
    if (closed) return;
    const items = paletteItems(state.input, COMMAND_INFOS);
    const frame = buildFrame({
      transcript: transcript.lines(),
      state,
      status: statusText(),
      items,
      cols: width(),
      rows: screen.rows,
    });
    paletteTop = frame.paletteTop;
    paletteCount = frame.paletteCount;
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
    transcript.write(`${ESC}2m\u203A ${text}${ESC}0m\n`);
    state.scroll = 0;
    if (text.startsWith('/')) void runCommand(text);
    else void runAgent(text);
  }

  function handleKey(key: Key) {
    const page = Math.max(1, paletteTop - 1);
    const result = reduce(state, key, { commands: COMMAND_INFOS, page, paletteTop, paletteCount });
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
  transcript.write(`${ESC}2mEntree envoie, "/" liste les commandes, Ctrl+C interrompt.${ESC}0m\n`);
  render();

  if (opts.initialPrompt?.trim()) await runAgent(opts.initialPrompt.trim());

  await finished;
}
