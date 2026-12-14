/**
 * DEMO 1 — Le protocole brut, sans abstraction.
 *
 * Objectif : voir de ses yeux ce que renvoie Ollama. Tant qu'on n'a pas vu
 * le NDJSON arriver ligne par ligne, tout le reste (normalisation, accumulateur,
 * boucle) ressemble a de la magie inutile.
 *
 * Prerequis : `ollama serve` lance, et un modele disponible.
 *   node demos/01-http-brut.ts [modele]
 */

import { loadDotEnv } from '../src/config.ts';

loadDotEnv();

loadDotEnv();

const baseUrl = process.env.OLLAMA_BASE_URL ?? 'http://localhost:11434';
const model = process.argv[2] ?? process.env.HARNESS_MODEL ?? 'qwen3.5:9b-q4_K_M';

const body = {
  model,
  stream: true,
  messages: [
    { role: 'system', content: 'Reponds en une phrase, sans preamble.' },
    { role: 'user', content: 'Explique en une phrase ce qu\'est un harness d\'agent.' },
  ],
  // think:false — sur un modele raisonneur, la reflexion consomme `num_predict`
  // avant le moindre mot de reponse. A retirer pour voir le phenomene.
  think: false,
  options: { temperature: 0.2, num_predict: 200 },
};

console.log(`POST ${baseUrl}/api/chat  (model=${model})\n--- lignes NDJSON brutes ---\n`);

let res: Response;
try {
  res = await fetch(`${baseUrl}/api/chat`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(body),
  });
} catch (err) {
  console.error(`Impossible de joindre Ollama sur ${baseUrl}.`);
  console.error(`Lancer: ollama serve   puis: ollama pull ${model}`);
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
let rawChars = 0;

while (true) {
  const { done, value } = await reader.read();
  if (done) break;
  buffer += decoder.decode(value, { stream: true });

  let i = buffer.indexOf('\n');
  while (i >= 0) {
    const line = buffer.slice(0, i).trim();
    buffer = buffer.slice(i + 1);
    i = buffer.indexOf('\n');
    if (!line) continue;

    rawChars += line.length;
    const chunk = JSON.parse(line) as {
      message?: { content?: string; thinking?: string; tool_calls?: unknown };
      done?: boolean;
      done_reason?: string;
      prompt_eval_count?: number;
      eval_count?: number;
    };

    // Les modeles "thinking" ecrivent d'abord dans message.thinking :
    // si vous ne voyez que des content="" avec done_reason=length, c'est ca.
    const content = chunk.message?.content || chunk.message?.thinking || '';
    const kind = chunk.message?.thinking ? 'thinking' : 'content ';
    const preview = content.length > 60 ? `${content.slice(0, 60)}...` : content;
    console.log(
      `done=${chunk.done ? 'true ' : 'false'} ${kind}=${JSON.stringify(preview).padEnd(66)}` +
        (chunk.done ? ` reason=${chunk.done_reason} in=${chunk.prompt_eval_count} out=${chunk.eval_count}` : ''),
    );
  }
}

console.log(`\n${rawChars} caracteres de JSON pour afficher une phrase.`);
console.log('A retenir : le texte utile est dans message.content, le reste est de la plomberie.');
