/**
 * Point d'entree du harness.
 *
 * Assemble les couches dans l'ordre ou elles ont ete apprises :
 * config -> provider -> outils -> prompt -> agent -> session -> rendu.
 */

import { parseArgs } from 'node:util';
import type { Message } from './core/types.ts';
import { loadDotEnv, resolveConfig, buildProvider } from './config.ts';
import { createAgent, type AgentStopReason } from './harness/agent.ts';
import { createIoGuard } from './harness/io.ts';
import { createPolicy, MODE_INFO, normalizeMode } from './harness/permissions.ts';
import { loadPlatform } from './harness/platform.ts';
import { buildSystemPrompt } from './harness/prompt.ts';
import { SessionStore } from './harness/session.ts';
import { createDefaultTools, createToolRegistry } from './harness/tools/index.ts';
import { createApprovalBridge, startRepl } from './cli/repl.ts';
import { startTui } from './cli/tui.ts';
import { createRenderer } from './cli/render.ts';

const HELP = `harness-lab — agent de code minimal, en couches

Usage:
  node src/main.ts                     REPL interactif
  node src/main.ts -p "ta demande"     mode non interactif (stdout uniquement)
  node src/main.ts --resume <id>       reprendre une session

Options:
  --provider <ollama|openai|mock>   provider d'inference
  --model <nom>                     modele
  --base-url <url>                  endpoint (OLLAMA_BASE_URL / OPENAI_BASE_URL)
  --api-key <cle>                   cle API (OPENAI_API_KEY)
  -p, --print <prompt>              executer puis sortir
  --resume <id>                     reprendre une session existante
  --cwd <dir>                       repertoire de travail
  --max-steps <n>                   iterations max de la boucle (defaut 20)
  --context-budget <n>              plafond total de tokens (defaut 30000, reserve sortie 4096)
  --token-budget <n>                budget total de tokens pour la session
  --think <on|off>                  activer/desactiver la reflexion du modele
  --mode <mode>                     permissions: default | accept | auto | read-only
  --read-only                       alias de --mode read-only
  --yolo                            alias de --mode auto
  --no-session                      ne pas persister la session
  --show-reasoning                  afficher le bloc de reflexion
  --no-tui                          REPL ligne a ligne au lieu de la TUI
  --no-color                        desactiver les couleurs
  -h, --help                        cette aide

Exemples:
  npm start
  node src/main.ts --provider openai --base-url http://localhost:11434/v1 --api-key ollama --model qwen3.5:9b-q4_K_M
  node src/main.ts -p "lis README.md et resume-le" --read-only
`;

async function main(): Promise<number> {
  loadDotEnv();

  let parsed: ReturnType<typeof parseArgs>;
  try {
    parsed = parseArgs({
      args: process.argv.slice(2),
      allowPositionals: true,
      options: {
        provider: { type: 'string' },
        model: { type: 'string' },
        'base-url': { type: 'string' },
        'api-key': { type: 'string' },
        print: { type: 'string', short: 'p' },
        resume: { type: 'string' },
        cwd: { type: 'string' },
        'max-steps': { type: 'string' },
        'context-budget': { type: 'string' },
        'token-budget': { type: 'string' },
        'read-only': { type: 'boolean' },
        yolo: { type: 'boolean' },
        mode: { type: 'string' },
        'no-session': { type: 'boolean' },
        'show-reasoning': { type: 'boolean' },
        'no-color': { type: 'boolean' },
        'no-tui': { type: 'boolean' },
        think: { type: 'string' },
        help: { type: 'boolean', short: 'h' },
      },
    });
  } catch (err) {
    process.stderr.write(`${(err as Error).message}\n\n${HELP}`);
    return 2;
  }

  const flags = parsed.values;
  if (flags.help) {
    process.stdout.write(HELP);
    return 0;
  }

  // parseArgs type chaque valeur en `string | boolean | (string|boolean)[]` :
  // on reestreint selon le type declare de l'option, sans cast.
  type FlagValue = string | boolean | (string | boolean)[] | undefined;
  const str = (v: FlagValue): string | undefined => (typeof v === 'string' ? v : undefined);
  const bool = (v: FlagValue): boolean | undefined => (typeof v === 'boolean' ? v : undefined);
  const num = (v: FlagValue): number | undefined => {
    const s = str(v);
    return s !== undefined ? Number(s) : undefined;
  };

  const cfg = resolveConfig({
    provider: str(flags.provider),
    model: str(flags.model),
    baseUrl: str(flags['base-url']),
    apiKey: str(flags['api-key']),
    cwd: str(flags.cwd),
    contextBudget: num(flags['context-budget']),
    maxSteps: num(flags['max-steps']),
    think: (() => {
      const t = str(flags.think);
      return t === undefined ? undefined : !/^(off|false|0|no)$/i.test(t);
    })(),
  });

  const provider = buildProvider(cfg);
  const tools = createDefaultTools();
  const registry = createToolRegistry(tools);
  const modeFlag = str(flags.mode);
  const policyMode = normalizeMode(modeFlag ?? (bool(flags['read-only']) ? 'read-only' : bool(flags.yolo) ? 'auto' : 'default'));
  if (!policyMode) {
    process.stderr.write(`mode inconnu: ${modeFlag}\nmodes: ${Object.keys(MODE_INFO).join(', ')}\n`);
    return 2;
  }
  // Objet mutable partage : /mode le change sans que rien d'autre ne le sache.
  const policy = createPolicy(policyMode);

  const systemPrompt = buildSystemPrompt({
    cwd: cfg.cwd,
    tools,
    model: cfg.model,
    provider: cfg.providerId,
  });

  // --- Session : creee, ou reprise.
  let session: SessionStore | undefined;
  let history: Message[] = [];
  const resume = str(flags.resume);
  if (!bool(flags['no-session'])) {
    try {
      if (resume) {
        session = await SessionStore.open(cfg.sessionDir, resume);
        history = session.messages.slice();
      } else {
        session = await SessionStore.create(cfg.sessionDir, {
          cwd: cfg.cwd,
          provider: cfg.providerId,
          model: cfg.model,
        });
      }
    } catch (err) {
      process.stderr.write(`session indisponible: ${(err as Error).message}\n`);
    }
  }

  const io = createIoGuard({
    warnMb: cfg.ioWarnMb,
    maxWriteMbPerTurn: cfg.maxWriteMbPerTurn,
    hotWrites: cfg.ioHotWrites,
    hotWindowMs: cfg.ioHotWindowMs,
    maxWritesPerFilePerTurn: cfg.maxWritesPerFilePerTurn,
  });

  // Référence vivante : /resume la remplace à chaud, l'agent la suit via setSession.
  const sessionRef: { current?: SessionStore } = { current: session };

  const agentPlaceholder: { agent?: ReturnType<typeof createAgent> } = {};
  async function resumeSession(idPrefix: string): Promise<string> {
    const metas = await SessionStore.list(cfg.sessionDir);
    const meta = metas.find((m) => m.id === idPrefix) ?? metas.find((m) => m.id.startsWith(idPrefix));
    if (!meta) return `session inconnue: ${idPrefix} — /sessions liste les ids`;
    const s = await SessionStore.open(cfg.sessionDir, meta.id);
    await s.flush();
    const agent = agentPlaceholder.agent!;
    const sys = agent.messages.filter((m) => m.role === 'system');
    agent.messages.length = 0;
    agent.messages.push(...sys, ...s.messages);
    agent.setSession(s);
    sessionRef.current = s;
    return `session reprise: ${meta.id} — ${s.messages.length} messages, ${s.bashLog.length} commandes bash`;
  }

  const approvalBridge = createApprovalBridge();
  const printFlag = str(flags.print);
  const printMode = printFlag !== undefined || parsed.positionals.length > 0;
  // La TUI n'a de sens que sur un vrai terminal : en pipe (`|`, CI, redirection)
  // on garde le REPL ligne a ligne, qui fonctionne, lui.
  const tui = !printMode && !bool(flags['no-tui']) && process.stdin.isTTY === true && process.stdout.isTTY === true;
  const logTarget: { sink: ((text: string) => void) | null } = { sink: null };

  const agent = createAgent({
    provider,
    model: cfg.model,
    tools,
    systemPrompt,
    cwd: cfg.cwd,
    history,
    maxSteps: cfg.maxSteps,
    contextBudget: cfg.contextBudget,
    reserveOutput: cfg.reserveOutput,
    maxOutputChars: 30_000,
    temperature: cfg.temperature,
    policy,
    approve: approvalBridge.approve,
    nonInteractive: printMode,
    session,
    io,
    tokenBudget: num(flags['token-budget']),
    log: (text: string) => (logTarget.sink ?? ((t: string) => process.stderr.write(t)))(text),
  });
  agentPlaceholder.agent = agent;

  const prompt =
    printFlag !== undefined
      ? printFlag
      : parsed.positionals.length > 0
        ? parsed.positionals.join(' ')
        : undefined;

  if (printMode && prompt) {
    // stdout ne recoit que la reponse finale : le reste (notices, tools) va sur
    // stderr, pour que `-p "..." > out.txt` produise un fichier propre.
    let finalText = '';
    let stopReason: AgentStopReason = 'error';
    for await (const event of agent.send(prompt)) {
      if (event.type === 'done') {
        stopReason = event.stopReason;
        finalText = event.text;
      }
      if (event.type === 'notice') process.stderr.write(`! ${event.text}\n`);
    }
    process.stdout.write(`${finalText.trimEnd()}\n`);
    if (session) process.stderr.write(`session: ${session.id}\n`);
    return stopReason === 'completed' ? 0 : 1;
  }

  const renderer = createRenderer({
    color: bool(flags['no-color']) ? false : undefined,
    showReasoning: bool(flags['show-reasoning']),
  });

  const env = loadPlatform(cfg.cwd);
  const banner = [
    `provider : ${cfg.providerId} (${cfg.model})\n`,
    `shell    : ${env.shell}\n`,
    `cwd      : ${cfg.cwd}\n`,
    `outils   : ${registry.names().join(', ')}\n`,
    `permis.  : ${policy.mode} — ${MODE_INFO[policy.mode]}\n`,
    `contexte : ${cfg.contextBudget} tokens (reserve sortie ${cfg.reserveOutput})\n`,
    `session  : ${session ? session.id : '(non persistee)'}\n`,
  ].join('');

  const commandCtx = {
    tools,
    sessionRef,
    resumeSession,
    provider: cfg.providerId,
    model: cfg.model,
    contextBudget: cfg.contextBudget,
    cwd: cfg.cwd,
    sessionDir: cfg.sessionDir,
    policy,
    io,
  };

  if (tui) {
    await startTui({
      agent,
      approvalBridge,
      banner: `${banner}\n`,
      initialPrompt: prompt,
      showReasoning: bool(flags['show-reasoning']),
      logTarget,
      commandCtx,
    });
    if (session) process.stdout.write(`session: ${session.id}\n`);
    return 0;
  }

  await startRepl({
    agent,
    renderer,
    approvalBridge,
    banner: `\n${banner}\n`,
    initialPrompt: prompt,
    commandCtx,
  });

  return 0;
}

main().then(
  (code) => {
    process.exitCode = code;
  },
  (err: unknown) => {
    process.stderr.write(`erreur fatale: ${err instanceof Error ? err.stack ?? err.message : String(err)}\n`);
    process.exitCode = 1;
  },
);
