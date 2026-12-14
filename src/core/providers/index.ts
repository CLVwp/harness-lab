/**
 * COUCHE 2 — Point d'entree unique : "donne-moi un provider, je te donne
 * le meme flux normalise". Le reste du harness n'importe JAMAIS un provider
 * directement, seulement cette fabrique.
 */

import type { Provider } from '../types.ts';
import { createMockProvider } from './mock.ts';
import { createOllamaProvider } from './ollama.ts';
import { createOpenAIProvider } from './openai.ts';

export type ProviderId = 'ollama' | 'openai' | 'mock';

export type ProviderConfig = {
  id: ProviderId;
  model?: string;
  baseUrl?: string;
  apiKey?: string;
  temperature?: number;
  /** Desactiver/forcer la reflexion des modeles qui en ont un. */
  think?: boolean;
  /** Ollama uniquement : num_ctx envoyé par requête (fenetre reelle allouée). */
  numCtx?: number;
};

export function createProvider(cfg: ProviderConfig): Provider {
  switch (cfg.id) {
    case 'ollama':
      return createOllamaProvider({
        model: cfg.model,
        baseUrl: cfg.baseUrl,
        temperature: cfg.temperature,
        think: cfg.think,
        numCtx: cfg.numCtx,
      });
    case 'openai':
      return createOpenAIProvider({
        model: cfg.model,
        baseUrl: cfg.baseUrl,
        apiKey: cfg.apiKey,
        temperature: cfg.temperature,
      });
    case 'mock':
      return createMockProvider([{ kind: 'text', text: 'mock provider pret.' }], { model: cfg.model });
    default: {
      const exhaustive: never = cfg.id;
      throw new Error(`provider inconnu: ${String(exhaustive)}`);
    }
  }
}

export { createMockProvider } from './mock.ts';
export { createOllamaProvider } from './ollama.ts';
export { createOpenAIProvider } from './openai.ts';
