/**
 * COUCHE 8 (support) — Budget de tokens.
 *
 * Un harness qui n'a pas de budget est un harness qui peut vider un compte.
 * Le budget est volontairement "dur" : depasse, on arrete proprement en
 * laissant la conversation dans un etat valide, au lieu de continuer en espérant.
 */

import type { Usage } from '../core/types.ts';

export class BudgetExceeded extends Error {
  spent: number;
  limit: number;
  constructor(spent: number, limit: number) {
    super(`budget de tokens depasse: ${spent} / ${limit}`);
    this.name = 'BudgetExceeded';
    this.spent = spent;
    this.limit = limit;
  }
}

export class TokenBudget {
  limit: number;
  spent = 0;
  inputTokens = 0;
  outputTokens = 0;
  /** appels provider effectues : sert a couper une boucle qui s'emballe. */
  calls = 0;

  constructor(limit?: number) {
    if (limit !== undefined && (!Number.isFinite(limit) || limit <= 0)) throw new Error('budget invalide');
    this.limit = limit ?? Number.POSITIVE_INFINITY;
  }

  add(usage: Usage): void {
    this.inputTokens += usage.inputTokens;
    this.outputTokens += usage.outputTokens;
    // Si le provider ne renvoie pas l'usage, on ne compte rien : le budget
    // ne peut alors proteger que via `calls`, pas les tokens.
    this.spent = this.inputTokens + this.outputTokens;
    this.calls += 1;
  }

  get remaining(): number {
    return Math.max(0, this.limit - this.spent);
  }

  get exhausted(): boolean {
    return this.spent >= this.limit;
  }

  get bounded(): boolean {
    return Number.isFinite(this.limit);
  }

  assert(): void {
    if (this.exhausted) throw new BudgetExceeded(this.spent, this.limit);
  }

  summary(): string {
    const calls = `${this.calls} appel(s) | in=${this.inputTokens} out=${this.outputTokens}`;
    if (!this.bounded) return `${this.spent} tokens, ${calls}`;
    const pct = Math.round((this.spent / this.limit) * 100);
    return `${this.spent}/${this.limit} tokens (${pct}%), ${calls}`;
  }
}
