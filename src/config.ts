/**
 * Configuration : env (+ .env) puis flags CLI. Un seul endroit qui decide
 * "qui parle et avec quel budget", pour que le reste du code recoive un objet
 * deja resolu.
 */

import { existsSync } from 'node:fs';
import { join } from 'node:path';
import type { Provider } from './core/types.ts';
import { createProvider, type ProviderId } from './core/providers/index.ts';

export type AppConfig = {
  providerId: ProviderId;
  model: string;
  baseUrl: string | undefined;
  apiKey: string | undefined;
  contextBudget: number;
  reserveOutput: number;
  maxSteps: number;
  cwd: string;
  sessionDir: string;
  temperature: number;
  think: boolean | undefined;
  /** Garde-fou I/O (protection SSD) : seuils du compteur d'écritures disque. */
  ioWarnMb: number;
  maxWriteMbPerTurn: number;
  ioHotWrites: number;
  ioHotWindowMs: number;
  maxWritesPerFilePerTurn: number;
};

export type ConfigOverrides = Partial<{
  provider: string;
  model: string;
  baseUrl: string;
  apiKey: string;
  contextBudget: number;
  maxSteps: number;
  cwd: string;
  temperature: number;
  think: boolean;
}>;

export function loadDotEnv(cwd = process.cwd()): void {
  const file = join(cwd, '.env');
  if (!existsSync(file)) return;
  try {
    // Natif Node 20.12+ : pas besoin de dotenv.
    process.loadEnvFile(file);
  } catch {
    // .env casse : on continue avec l'environnement existant.
  }
}

function num(value: string | undefined, fallback: number): number {
  const n = Number(value);
  return Number.isFinite(n) && n > 0 ? n : fallback;
}

const DEFAULTS: Record<ProviderId, { model: string; baseUrl: string }> = {
  // qwen3.5:9b-q4_K_M : 262144 tokens natifs, tools + thinking. Sur Ollama,
  // monter num_ctx via OLLAMA_CONTEXT_LENGTH=32768 (voir .env.example).
  ollama: { model: 'qwen3.5:9b-q4_K_M', baseUrl: 'http://localhost:11434' },
  openai: { model: 'gpt-4o-mini', baseUrl: 'https://api.openai.com/v1' },
  mock: { model: 'mock-1', baseUrl: '' },
};

export function resolveConfig(overrides: ConfigOverrides = {}): AppConfig {
  const rawId = (overrides.provider ?? process.env.HARNESS_PROVIDER ?? 'ollama').toLowerCase();
  const providerId: ProviderId =
    rawId === 'openai' || rawId === 'mock' || rawId === 'ollama' ? rawId : 'ollama';

  const env = process.env;
  const baseUrl =
    overrides.baseUrl ??
    (providerId === 'ollama' ? env.OLLAMA_BASE_URL : env.OPENAI_BASE_URL) ??
    DEFAULTS[providerId].baseUrl;
  const apiKey = overrides.apiKey ?? env.OPENAI_API_KEY;
  const cwd = overrides.cwd ?? process.cwd();

  return {
    providerId,
    model:
      overrides.model ??
      env.HARNESS_MODEL ??
      (providerId === 'ollama' ? env.OLLAMA_MODEL : env.OPENAI_MODEL) ??
      DEFAULTS[providerId].model,
    baseUrl,
    apiKey,
    // Semantique : contextBudget = plafond TOTAL (contexte envoye + sortie).
    // L'agent envoie au plus contextBudget - reserveOutput = 25904 tokens, et
    // 25904 + 4096 = 30000 <= 32768 (OLLAMA_CONTEXT_LENGTH) : on tient dans la
    // fenetre reelle du provider, sinon Ollama renvoie une erreur de contexte.
    contextBudget: overrides.contextBudget ?? num(env.HARNESS_CONTEXT_BUDGET, 30_000),
    reserveOutput: num(env.HARNESS_RESERVE_OUTPUT, 4_096),
    maxSteps: overrides.maxSteps ?? num(env.HARNESS_MAX_STEPS, 20),
    cwd,
    sessionDir: env.HARNESS_SESSION_DIR ?? join(cwd, '.harness', 'sessions'),
    temperature: overrides.temperature ?? 0.2,
    think: overrides.think ?? parseThink(env.HARNESS_THINK),
    ioWarnMb: num(env.HARNESS_IO_WARN_MB, 50),
    maxWriteMbPerTurn: num(env.HARNESS_MAX_WRITE_MB_PER_TURN, 20),
    ioHotWrites: num(env.HARNESS_IO_HOT_WRITES, 8),
    ioHotWindowMs: num(env.HARNESS_IO_HOT_WINDOW_MS, 10_000),
    maxWritesPerFilePerTurn: num(env.HARNESS_MAX_WRITES_PER_FILE_PER_TURN, 20),
  };
}

function parseThink(value: string | undefined): boolean | undefined {
  if (value === undefined || value === '') return undefined;
  return value === '1' || value.toLowerCase() === 'true' || value.toLowerCase() === 'on';
}

export function buildProvider(cfg: AppConfig): Provider {
  return createProvider({
    id: cfg.providerId,
    model: cfg.model,
    baseUrl: cfg.baseUrl,
    apiKey: cfg.apiKey,
    temperature: cfg.temperature,
    think: cfg.think,
    // Ollama sert num_ctx=4096 par defaut, meme si le modele annonce 256k :
    // on demande explicitement la fenetre correspondant au budget du harness
    // (contexte max envoye + reserve de sortie tient dans contextBudget).
    numCtx: cfg.providerId === 'ollama' ? cfg.contextBudget : undefined,
  });
}
