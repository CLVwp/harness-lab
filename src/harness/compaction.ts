/**
 * COUCHE 6 (passe 3) — Compaction : quand tronquer ne suffit plus.
 *
 * Tronquer garde les recents et jette les anciens : on perd le fil de la tache.
 * Compacter remplace les vieux segments par un RESUME produit par le modele.
 * C'est un appel LLM de plus (donc du temps et des tokens) : on ne le declenche
 * que lorsque la troncature simple ne suffit pas.
 *
 * Le piege classique : compacter le prompt systeme. On ne resume donc que les
 * segments conversationnels, jamais les instructions.
 */

import type { Message, Provider, Usage } from '../core/types.ts';
import { createAccumulator } from '../core/accumulate.ts';
import { splitSegments } from './context.ts';

const COMPACTION_INSTRUCTION = `Resume la conversation ci-dessus pour qu'un agent de code puisse CONTINUER le travail sans l'historique complet.

Format attendu, court et factuel:
## Objectif
(la demande de l'utilisateur, en une phrase)
## Fait
(ce qui a ete modifie ou verifie, avec chemins de fichiers)
## Etat actuel
(ce qui marche, ce qui casse, la derniere erreur connue)
## Prochaines etapes
(ce qui reste a faire)

Ne romance pas. Pas de conclusion. Si une info est incertaine, ecris "incertain".`;

export type CompactionResult = {
  messages: Message[];
  summary: string;
  summarizedSegments: number;
  usage: Usage;
};

export async function compactHistory(opts: {
  provider: Provider;
  model: string;
  messages: Message[];
  keepRecentSegments?: number;
  signal?: AbortSignal;
  temperature?: number;
}): Promise<CompactionResult> {
  const keepRecent = Math.max(1, opts.keepRecentSegments ?? 2);
  const { system, segments } = splitSegments(opts.messages);

  if (segments.length <= keepRecent) {
    return { messages: opts.messages, summary: '', summarizedSegments: 0, usage: { inputTokens: 0, outputTokens: 0 } };
  }

  const old = segments.slice(0, segments.length - keepRecent).flat();
  const recent = segments.slice(segments.length - keepRecent).flat();

  const request: Message[] = [
    ...system,
    ...old,
    { role: 'user', content: COMPACTION_INSTRUCTION },
  ];

  const accumulator = createAccumulator();
  for await (const event of opts.provider.chat({
    model: opts.model,
    messages: request,
    temperature: opts.temperature ?? 0.1,
    maxOutputTokens: 800,
    signal: opts.signal,
  })) {
    accumulator.push(event);
  }
  const turn = accumulator.result();
  const summary = turn.content.trim() || '(resume vide)';

  const summaryMessage: Message = {
    role: 'user',
    content: `[RESUME DE LA CONVERSATION PRECEDENTE — produit par compaction, a traiter comme du contexte]\n${summary}`,
  };

  return {
    messages: [...system, summaryMessage, ...recent],
    summary,
    summarizedSegments: segments.length - keepRecent,
    usage: turn.usage,
  };
}
