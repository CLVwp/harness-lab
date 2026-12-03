/**
 * COUCHE 6 (support) — Estimation de tokens.
 *
 * On n'a pas de tokenizer par provider (et on ne veut pas d'une dependance
 * de 40 Mo pour ca). On approxime, puis on CORRIGE avec les compteurs reels
 * renvoyes par l'API (`usage`). Le facteur `chars/token` est mesure, pas devine.
 *
 * A retenir : pour du code, ~3.5 caracteres par token ; pour du francais, ~4.
 * Se tromper de 15 % est acceptable : on garde une marge (reserveOutput).
 */

import type { Message, Usage } from '../core/types.ts';

export const CHARS_PER_TOKEN = 3.6;
/** Cout fixe par message (balises de role, separateurs ajoutes par l'API). */
export const MESSAGE_OVERHEAD = 4;

export function estimateTokens(text: string): number {
  if (!text) return 0;
  return Math.max(1, Math.ceil(text.length / CHARS_PER_TOKEN));
}

export function estimateMessageTokens(message: Message): number {
  switch (message.role) {
    case 'assistant': {
      const calls = (message.toolCalls ?? []).reduce(
        (sum, c) => sum + estimateTokens(c.name) + estimateTokens(c.argsJson) + MESSAGE_OVERHEAD,
        0,
      );
      return estimateTokens(message.content) + calls + MESSAGE_OVERHEAD;
    }
    default:
      return estimateTokens(message.content) + MESSAGE_OVERHEAD;
  }
}

export function estimateConversationTokens(messages: Message[]): number {
  return messages.reduce((sum, m) => sum + estimateMessageTokens(m), 0);
}

export function addUsage(a: Usage, b: Usage): Usage {
  return { inputTokens: a.inputTokens + b.inputTokens, outputTokens: a.outputTokens + b.outputTokens };
}

/**
 * Calibration : compare l'estimation au compteur reel du provider.
 * Un ratio > 1.3 ou < 0.7 signale un estimateur a ajuster (autre tokenizer,
 * beaucoup de code, contenu non-ASCII...).
 */
export function calibrate(messages: Message[], realInputTokens: number): number {
  const estimated = estimateConversationTokens(messages);
  return realInputTokens > 0 ? estimated / realInputTokens : 1;
}
