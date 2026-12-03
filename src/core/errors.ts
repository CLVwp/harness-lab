/**
 * COUCHE 7 (partie 1) — Erreurs typées.
 *
 * Un harness qui traite toutes les erreurs pareil est un harness qui rame :
 * il reessaie les 401, abandonne sur un 429, et casse sur un contexte trop long.
 * La classification est donc la fondation de la couche robustesse.
 */

export type ErrorKind =
  | 'rate_limit'
  | 'server'
  | 'network'
  | 'bad_request'
  | 'auth'
  | 'context_overflow'
  | 'timeout'
  | 'aborted'
  | 'bad_tool_args'
  | 'unknown';

export class ProviderError extends Error {
  kind: ErrorKind;
  status: number | undefined;
  retryable: boolean;
  body: string | undefined;

  constructor(
    message: string,
    opts: { kind?: ErrorKind; status?: number; retryable?: boolean; body?: string; cause?: unknown } = {},
  ) {
    super(message, opts.cause === undefined ? undefined : { cause: opts.cause });
    this.name = 'ProviderError';
    this.kind = opts.kind ?? 'unknown';
    this.status = opts.status;
    this.retryable = opts.retryable ?? defaultRetryable(this.kind);
  }
}

export function defaultRetryable(kind: ErrorKind): boolean {
  // 429 et 5xx sont transitoires. 400/401/overflow ne le sont jamais :
  // reessayer a l'identique ne peut que reproduire l'echec.
  return kind === 'rate_limit' || kind === 'server' || kind === 'network' || kind === 'timeout';
}

/** Traduit un status HTTP + corps de reponse en erreur classifiee. */
export function classifyHttpError(status: number, body: string): ProviderError {
  const snippet = body.slice(0, 400);
  // Les APIs signalent un depassement de contexte de facons tres variees.
  if (/context length|context window|too many tokens|maximum context|prompt is too long/i.test(body)) {
    return new ProviderError(`contexte trop long (${status})`, {
      kind: 'context_overflow',
      status,
      body: snippet,
    });
  }
  if (status === 429) {
    return new ProviderError('rate limit', { kind: 'rate_limit', status, body: snippet });
  }
  if (status === 401 || status === 403) {
    return new ProviderError(`authentification refusee (${status})`, { kind: 'auth', status, body: snippet });
  }
  if (status === 400 || status === 404 || status === 422) {
    return new ProviderError(`requete invalide (${status})`, { kind: 'bad_request', status, body: snippet });
  }
  if (status >= 500) {
    return new ProviderError(`erreur serveur (${status})`, { kind: 'server', status, body: snippet });
  }
  return new ProviderError(`erreur HTTP ${status}`, { kind: 'unknown', status, body: snippet });
}

/** Normalise les erreurs de `fetch` (reseau, DNS, abort, timeout). */
export function classifyFetchError(err: unknown, signal?: AbortSignal): ProviderError {
  if (err instanceof ProviderError) return err;
  if (signal?.aborted) {
    return new ProviderError('requete annulee', { kind: 'aborted', retryable: false, cause: err });
  }
  const name = err instanceof Error ? err.name : '';
  const message = err instanceof Error ? err.message : String(err);
  if (name === 'TimeoutError' || name === 'AbortError') {
    return new ProviderError('timeout du provider', { kind: 'timeout', cause: err });
  }
  return new ProviderError(`erreur reseau: ${message}`, { kind: 'network', cause: err });
}
