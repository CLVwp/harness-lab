/**
 * DEMO 2 — Le meme besoin, en SSE compatible OpenAI.
 *
 * Astuce : Ollama expose aussi /v1 (compatible OpenAI). On peut donc comparer
 * les deux protocoles sur le MEME modele local, sans cle API :
 *   node demos/02-openai-sse.ts
 *
 * A observer : `data: ` prefixes, la sentinelle `[DONE]`, et surtout les
 * `tool_calls` en deltas indexes dont les arguments sont une chaine JSON
 * construite morceau par morceau (la source de 90 % des bugs de harness).
 */

import { loadDotEnv } from '../src/config.ts';

loadDotEnv();

const baseUrl = (process.env.OPENAI_BASE_URL ?? 'http://localhost:11434/v1').replace(/\/+$/, '');
const apiKey = process.env.OPENAI_API_KEY ?? 'ollama';
const model = process.argv[2] ?? process.env.HARNESS_MODEL ?? 'qwen3.5:9b-q4_K_M';

const body = {
  model,
  stream: true,
  stream_options: { include_usage: true },
  messages: [
    { role: 'system', content: 'Tu es concis.' },
    { role: 'user', content: 'Donne le nom de trois commandes git, separees par des virgules.' },
  ],
  tools: [
    {
      type: 'function',
      function: {
        name: 'read_file',
        description: 'Lit un fichier',
        parameters: { type: 'object', properties: { path: { type: 'string' } }, required: ['path'] },
      },
    },
  ],
};

console.log(`POST ${baseUrl}/chat/completions  (model=${model})\n`);

let res: Response;
try {
  res = await fetch(`${baseUrl}/chat/completions`, {
    method: 'POST',
    headers: { 'content-type': 'application/json', authorization: `Bearer ${apiKey}` },
    body: JSON.stringify(body),
  });
} catch (err) {
  console.error(`Endpoint injoignable: ${baseUrl}`);
  console.error('Ollama: lancer `ollama serve` (le endpoint /v1 est servi par defaut).');
  console.error(String(err));
  process.exit(1);
}

if (!res.ok || !res.body) {
  console.error(`HTTP ${res.status}: ${await res.text()}`);
  process.exit(1);
}

const reader = res.body.getReader();
const decoder = new TextDecoder();
let buffer = '';
let text = '';
const toolArgs = new Map<number, string>();

while (true) {
  const { done, value } = await reader.read();
  if (done) break;
  buffer += decoder.decode(value, { stream: true });

  let sep = buffer.indexOf('\n\n');
  while (sep >= 0) {
    const block = buffer.slice(0, sep);
    buffer = buffer.slice(sep + 2);
    sep = buffer.indexOf('\n\n');

    for (const line of block.split('\n')) {
      if (!line.startsWith('data:')) continue;
      const payload = line.slice(5).trim();
      if (payload === '[DONE]') {
        console.log('\n[done]');
        continue;
      }
      const chunk = JSON.parse(payload) as {
        choices?: {
          delta?: { content?: string; tool_calls?: { index?: number; id?: string; function?: { name?: string; arguments?: string } }[] };
          finish_reason?: string;
        }[];
        usage?: { prompt_tokens?: number; completion_tokens?: number };
      };

      const choice = chunk.choices?.[0];
      const delta = choice?.delta;
      if (delta?.content) {
        text += delta.content;
        process.stdout.write(delta.content);
      }
      for (const call of delta?.tool_calls ?? []) {
        const index = call.index ?? 0;
        toolArgs.set(index, (toolArgs.get(index) ?? '') + (call.function?.arguments ?? ''));
        console.log(`\n[tool_call ${index}] id=${call.id} name=${call.function?.name} args+=${JSON.stringify(call.function?.arguments)}`);
      }
      if (choice?.finish_reason) console.log(`\n[finish_reason=${choice.finish_reason}]`);
      if (chunk.usage) console.log(`[usage] in=${chunk.usage.prompt_tokens} out=${chunk.usage.completion_tokens}`);
    }
  }
}

console.log(`\n\nTexte reconstitue: ${JSON.stringify(text.trim())}`);
if (toolArgs.size > 0) {
  for (const [index, args] of toolArgs) console.log(`Arguments du tool_call ${index}: ${args}`);
}
