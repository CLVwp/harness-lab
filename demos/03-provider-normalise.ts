/**
 * DEMO 3 — La couche d'abstraction en action.
 *
 * MEME code appelant, TROIS providers. C'est tout l'interet de la couche 2 :
 * au-dessus du `Provider`, plus personne ne sait qui parle.
 *
 *   node demos/03-provider-normalise.ts ollama    (ou: openai | mock)
 */

import { loadDotEnv } from '../src/config.ts';
import { createOllamaProvider } from '../src/core/providers/ollama.ts';
import { createOpenAIProvider } from '../src/core/providers/openai.ts';
import { createMockProvider } from '../src/core/providers/mock.ts';
import { createAccumulator } from '../src/core/accumulate.ts';
import type { Provider } from '../src/core/types.ts';

loadDotEnv();

const which = (process.argv[2] ?? 'mock').toLowerCase();

const providers: Record<string, () => Provider> = {
  ollama: () => createOllamaProvider({ model: process.env.HARNESS_MODEL ?? 'qwen3.5:9b-q4_K_M' }),
  openai: () =>
    createOpenAIProvider({
      model: process.env.HARNESS_MODEL ?? 'qwen3.5:9b-q4_K_M',
      baseUrl: process.env.OPENAI_BASE_URL ?? 'http://localhost:11434/v1',
      apiKey: process.env.OPENAI_API_KEY ?? 'ollama',
    }),
  mock: () =>
    createMockProvider([
      { kind: 'text', text: 'Bonjour. Je suis un flux normalise, sans reseau.' },
      { kind: 'tools', text: 'Je vais lire le README.', calls: [{ name: 'read_file', args: { path: 'README.md' } }] },
    ]),
};

const factory = providers[which];
if (!factory) {
  console.error(`provider inconnu: ${which} (choix: ${Object.keys(providers).join(', ')})`);
  process.exit(1);
}

const provider = factory();
const messages = [
  { role: 'system' as const, content: 'Tu es concis.' },
  { role: 'user' as const, content: 'Bonjour, que sais-tu faire ?' },
];

const tools = [
  {
    name: 'read_file',
    description: 'Lit un fichier',
    parameters: { type: 'object', properties: { path: { type: 'string' } }, required: ['path'] },
  },
];

console.log(`provider=${provider.id} model=${provider.defaultModel}\n--- evenements normalises ---`);

const accumulator = createAccumulator();
for await (const event of provider.chat({ model: provider.defaultModel, messages, tools })) {
  accumulator.push(event);
  console.log(JSON.stringify(event));
}

const turn = accumulator.result();
console.log('\n--- tour reassemble ---');
console.log(JSON.stringify(turn, null, 2));
console.log('\nLe harness ne verra jamais que cet objet. Les dialectes sont restes en bas.');
