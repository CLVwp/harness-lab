/**
 * COUCHE 7 — Retry + backoff.
 *
 * Deux subtilites qu'on ne voit qu'en production :
 *
 * 1. Un flux ne se rejoue pas a moitie. Si des tokens sont deja partis au client,
 *    reessayer produirait un texte duplique. On ne retente donc QUE si l'echec
 *    survient avant le premier evenement (handshake, 429, 503).
 *
 * 2. Le jitter n'est pas cosmetique : sans lui, 50 clients qui prennent un 429
 *    en meme temps repartent en meme temps et re-remplissent le seau.
 */

import { ProviderError } from '../core/errors.ts';

export type RetryOptions = {
  attempts?: number;
  baseDelayMs?: number;
  maxDelayMs?: number;
  signal?: AbortSignal;
  shouldRetry?: (err: unknown) => boolean;
  onRetry?: (info: { attempt: number; delayMs: number; error: unknown }) => void;
};

export function isRetryable(err: unknown): boolean {
  if (err instanceof ProviderError) return err.retryable;
  return false;
}

/** Exponential backoff + full jitter : uniforme dans [0, min(cap, base*2^n)]. */
export function backoffDelay(attempt: number, baseDelayMs = 500, maxDelayMs = 8000, random = Math.random): number {
  const ceiling = Math.min(maxDelayMs, baseDelayMs * 2 ** (attempt - 1));
  return Math.round(random() * ceiling);
}

export async function withRetry<T>(
  fn: (attempt: number) => Promise<T>,
  opts: RetryOptions = {},
): Promise<T> {
  const attempts = opts.attempts ?? 3;
  const shouldRetry = opts.shouldRetry ?? isRetryable;

  for (let attempt = 1; ; attempt += 1) {
    try {
      return await fn(attempt);
    } catch (err) {
      if (attempt >= attempts || !shouldRetry(err) || opts.signal?.aborted) throw err;
      const delayMs = backoffDelay(attempt, opts.baseDelayMs, opts.maxDelayMs);
      opts.onRetry?.({ attempt, delayMs, error: err });
      await sleepAbortable(delayMs, opts.signal);
    }
  }
}

export type StreamRetryOptions = RetryOptions & {
  /** Nombre max d'evenements deja emis avant d'interdire le retry (defaut 0). */
  maxEmittedBeforeRetry?: number;
};

export async function* streamWithRetry<T>(
  open: (attempt: number) => AsyncGenerator<T, void, void>,
  opts: StreamRetryOptions = {},
): AsyncGenerator<T, void, void> {
  const attempts = opts.attempts ?? 3;
  const shouldRetry = opts.shouldRetry ?? isRetryable;
  const maxEmitted = opts.maxEmittedBeforeRetry ?? 0;

  for (let attempt = 1; ; attempt += 1) {
    let emitted = 0;
    try {
      for await (const event of open(attempt)) {
        emitted += 1;
        yield event;
      }
      return;
    } catch (err) {
      const canRetry =
        attempt < attempts &&
        emitted <= maxEmitted &&
        shouldRetry(err) &&
        !opts.signal?.aborted;
      if (!canRetry) throw err;
      const delayMs = backoffDelay(attempt, opts.baseDelayMs, opts.maxDelayMs);
      opts.onRetry?.({ attempt, delayMs, error: err });
      await sleepAbortable(delayMs, opts.signal);
    }
  }
}

export function sleepAbortable(ms: number, signal?: AbortSignal): Promise<void> {
  if (ms <= 0) return Promise.resolve();
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      cleanup();
      resolve();
    }, ms);
    const onAbort = () => {
      cleanup();
      reject(new ProviderError('retry annule', { kind: 'aborted', retryable: false }));
    };
    const cleanup = () => {
      clearTimeout(timer);
      signal?.removeEventListener('abort', onAbort);
    };
    signal?.addEventListener('abort', onAbort, { once: true });
  });
}
