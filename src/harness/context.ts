/**
 * COUCHE 6 — Gestion du contexte : le vrai sujet d'un harness.
 *
 * Un agent de code meurt de deux facons : il boucle, ou il sature sa fenetre.
 * Ici on traite la saturation en trois passes, du moins destructeur au plus :
 *
 *   1. Tronquer les vieux resultats d'outils (un `grep` de 4000 tokens ne sert
 *      generalement plus apres deux tours, alors que la question de l'utilisateur
 *      reste importante).
 *   2. Supprimer les segments les plus anciens, par blocs indivisibles.
 *   3. (optionnel) Compacter via un appel LLM de resume -> `compaction.ts`.
 *
 * Pourquoi des "segments" et pas des messages ? Parce qu'un message `tool` est
 * orphelin sans l'assistant qui l'a demande : la plupart des APIs rejettent la
 * conversation. On ne coupe jamais au milieu d'un echange d'outils.
 */

import type { Message } from '../core/types.ts';
import { estimateConversationTokens, estimateMessageTokens } from './tokens.ts';

export type ContextOptions = {
  /** Tokens d'entree disponibles (fenetre moins la sortie reservee). */
  budget: number;
  /** Nombre de segments recents a ne jamais supprimer. */
  keepRecentSegments?: number;
  /** Cap par resultat d'outil, en tokens (defaut 1500). */
  toolResultCapTokens?: number;
};

export type ContextPlan = {
  messages: Message[];
  beforeTokens: number;
  afterTokens: number;
  droppedSegments: number;
  truncatedToolResults: number;
  /** Dernier recours : messages (hors systeme) coupes en deux pour tenir. */
  hardTruncatedMessages: number;
  overBudget: boolean;
  /** true si la passe 1 ou 2 a modifie la conversation. */
  changed: boolean;
};

const TRUNCATION_NOTE = (omitted: number) =>
  `\n[... resultat tronque par le harness : ${omitted} caracteres omis ...]`;

export function splitSegments(messages: Message[]): { system: Message[]; segments: Message[][] } {
  const system = messages.filter((m) => m.role === 'system');
  const rest = messages.filter((m) => m.role !== 'system');
  const segments: Message[][] = [];
  for (const message of rest) {
    if (segments.length === 0 || message.role === 'user') segments.push([message]);
    else segments[segments.length - 1].push(message);
  }
  return { system, segments };
}

export function fitContext(messages: Message[], opts: ContextOptions): ContextPlan {
  const keepRecent = Math.max(1, opts.keepRecentSegments ?? 2);
  const toolCap = opts.toolResultCapTokens ?? 1500;
  const capChars = Math.floor(toolCap * 3.6);
  const beforeTokens = estimateConversationTokens(messages);

  const { system, segments } = splitSegments(messages);
  const dropped: boolean[] = segments.map(() => false);
  let truncatedToolResults = 0;
  // Un message deja tronque garde un contenu > cap (la note explicative) :
  // sans ce garde-fou, la passe 1 le retronquerait indefiniment.
  const alreadyTruncated = new Set<string>();

  const tokensNow = () =>
    estimateConversationTokens(system) +
    segments.reduce(
      (sum, seg, i) => (dropped[i] ? sum : sum + seg.reduce((s, m) => s + estimateMessageTokens(m), 0)),
      0,
    );

  let total = tokensNow();

  // --- Passe 1 : tronquer les resultats d'outils trop gros, du plus gros au plus petit.
  while (total > opts.budget) {
    let bestIndex = -1;
    let bestSize = capChars;
    segments.forEach((seg, i) => {
      if (dropped[i]) return;
      seg.forEach((m, j) => {
        if (m.role !== 'tool') return;
        if (alreadyTruncated.has(`${i}:${j}`)) return;
        if (m.content.length > bestSize) {
          bestSize = m.content.length;
          bestIndex = i * 1000 + j;
        }
      });
    });
    if (bestIndex < 0) break;

    const segIndex = Math.floor(bestIndex / 1000);
    const msgIndex = bestIndex % 1000;
    const target = segments[segIndex][msgIndex] as Extract<Message, { role: 'tool' }>;
    const omitted = target.content.length - capChars;
    alreadyTruncated.add(`${segIndex}:${msgIndex}`);
    segments[segIndex][msgIndex] = { ...target, content: target.content.slice(0, capChars) + TRUNCATION_NOTE(omitted) };
    truncatedToolResults += 1;
    total = tokensNow();
  }

  // --- Passe 2 : supprimer les segments les plus anciens (jamais les `keepRecent` derniers).
  let droppedSegments = 0;
  while (total > opts.budget) {
    const aliveIndexes = dropped.map((d, i) => (d ? -1 : i)).filter((i) => i >= 0);
    if (aliveIndexes.length <= keepRecent) break;
    const oldest = aliveIndexes[0];
    dropped[oldest] = true;
    droppedSegments += 1;
    total = tokensNow();
  }

  // --- Passe 3 : dernier recours. Si meme les `keepRecent` derniers segments
  // depassent (un seul gros collage, un tour enorme), on coupe le contenu le
  // plus long en deux. On ne supprime aucun message : la conversation reste
  // structurellement valide, elle perd juste du texte.
  let hardTruncatedMessages = 0;
  while (total > opts.budget && hardTruncatedMessages < 60) {
    let longest: { seg: number; msg: number; len: number } | null = null;
    segments.forEach((seg, i) => {
      if (dropped[i]) return;
      seg.forEach((m, j) => {
        if (m.role === 'system') return;
        if (m.content.length > (longest?.len ?? 0)) longest = { seg: i, msg: j, len: m.content.length };
      });
    });
    const target = longest as { seg: number; msg: number; len: number } | null;
    if (!target || target.len <= 400) break;
    const message = segments[target.seg][target.msg];
    const keep = Math.max(200, Math.floor(message.content.length / 2));
    const omitted = message.content.length - keep;
    segments[target.seg][target.msg] = {
      ...message,
      content: message.content.slice(0, keep) + TRUNCATION_NOTE(omitted),
    } as Message;
    hardTruncatedMessages += 1;
    total = tokensNow();
  }

  const kept = segments.flatMap((seg, i) => (dropped[i] ? [] : seg));
  const afterTokens = total;

  return {
    messages: [...system, ...kept],
    beforeTokens,
    afterTokens,
    droppedSegments,
    truncatedToolResults,
    hardTruncatedMessages,
    overBudget: afterTokens > opts.budget,
    changed: droppedSegments > 0 || truncatedToolResults > 0 || hardTruncatedMessages > 0,
  };
}
