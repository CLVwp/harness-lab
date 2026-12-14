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

  const cfg = resolveConfig({
    provider: flags.provider,
    model: flags.model,
    baseUrl: flags['base-url'],
    apiKey: flags['api-key'],
    cwd: flags.cwd,
    contextBudget: flags['context-budget'] ? Number(flags['context-budget']) : undefined,
    maxSteps: flags['max-steps'] ? Number(flags['max-steps']) : undefined,
    think: flags.think === undefined ? undefined : !/^(off|false|0|no)$/i.test(flags.think),
  });

  const provider = buildProvider(cfg);
  const tools = createDefaultTools();
  const registry = createToolRegistry(tools);
  const policyMode = normalizeMode(flags.mode ?? (flags['read-only'] ? 'read-only' : flags.yolo ? 'auto' : 'default'));
  if (!policyMode) {
    process.stderr.write(`mode inconnu: ${flags.mode}\nmodes: ${Object.keys(MODE_INFO).join(', ')}\n`);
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
  if (!flags['no-session']) {
    try {
      if (flags.resume) {
        session = await SessionStore.open(cfg.sessionDir, flags.resume);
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

  const approvalBridge = createApprovalBridge();
  const printMode = flags.print !== undefined || parsed.positionals.length > 0;
  // La TUI n'a de sens que sur un vrai terminal : en pipe (`|`, CI, redirection)
  // on garde le REPL ligne a ligne, qui fonctionne, lui.
  const tui = !printMode && !flags['no-tui'] && process.stdin.isTTY === true && process.stdout.isTTY === true;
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
    tokenBudget: flags['token-budget'] ? Number(flags['token-budget']) : undefined,
    log: (text: string) => (logTarget.sink ?? ((t: string) => process.stderr.write(t)))(text),
  });

  const prompt =
    flags.print !== undefined
      ? String(flags.print)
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
    color: flags['no-color'] ? false : undefined,
    showReasoning: flags['show-reasoning'],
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
    session,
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
      showReasoning: flags['show-reasoning'],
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
