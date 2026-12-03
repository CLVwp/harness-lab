/**
 * COUCHE 5 (support) — Le prompt systeme.
 *
 * Un harness se juge d'abord la-dessus. Un prompt systeme efficace est court,
 * factuel, et donne : ou on est, ce qu'on peut faire, comment travailler,
 * et ce qui est interdit. Les longues listes de regies se diluent.
 *
 * On charge aussi AGENTS.md s'il existe : c'est le point d'entree standard
 * pour les conventions d'un depot (meme idee que les fichiers de regles des
 * autres CLI de code).
 */

import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { loadPlatform, platformSection } from './platform.ts';
import type { Tool } from './tools/types.ts';

export type SystemPromptOptions = {
  cwd: string;
  tools: Tool[];
  model: string;
  provider: string;
  extra?: string;
};

export function loadAgentsMd(cwd: string, maxChars = 8000): string | undefined {
  const file = join(cwd, 'AGENTS.md');
  if (!existsSync(file)) return undefined;
  try {
    const text = readFileSync(file, 'utf8').trim();
    if (!text) return undefined;
    return text.length > maxChars ? `${text.slice(0, maxChars)}\n[... AGENTS.md tronque ...]` : text;
  } catch {
    return undefined;
  }
}

export function buildSystemPrompt(opts: SystemPromptOptions): string {
  const readOnly = opts.tools.filter((t) => t.readOnly).map((t) => t.name);
  const mutating = opts.tools.filter((t) => !t.readOnly).map((t) => t.name);
  const agents = loadAgentsMd(opts.cwd);
  // L'environnement vient tot, une seule fois : c'est ce qui evite que le
  // modele decouvre a ses frais qu'il n'y a pas de `ls` sur cette machine.
  const platform = platformSection(loadPlatform(opts.cwd));

  const parts = [
    'Tu es un agent de code dans un terminal.',
    `Provider: ${opts.provider} (${opts.model}).`,
    '',
    platform,
    '',
    '## Outils',
    `Lecture seule: ${readOnly.join(', ') || '(aucun)'}`,
    `Modifiants: ${mutating.join(', ') || '(aucun)'}`,
    'Appelle un seul outil a la fois quand les appels dependent les uns des autres.',
    'Ne devine jamais le contenu d\'un fichier: lis-le avant de le modifier.',
    '',
    '## Methode',
    '1. Explore: glob/grep/list_dir pour trouver les fichiers utiles, puis read_file.',
    '2. Modifie: edit_file avec un extrait exact, ou write_file pour un fichier neuf.',
    '3. Verifie: lance les tests ou la commande de build et lis la sortie.',
    '4. Reponds court: ce que tu as change, et la preuve que ca marche.',
    '',
    '## Regles',
    "- Une seule modification ciblee a la fois. Pas de refactor non demande.",
    "- Ne touche pas aux fichiers que la demande ne concerne pas.",
    "- Si une commande echoue, lis l'erreur avant de reessayer; apres deux echecs, change d'approche.",
    "- Ne pretends jamais avoir verifie sans avoir execute la verification.",
    "- Si une action est bloquee par la politique de permissions, explique-le au lieu de contourner.",
  ];

  if (agents) {
    parts.push('', '## Instructions du depot (AGENTS.md)', agents);
  }
  if (opts.extra) parts.push('', opts.extra);
  return parts.join('\n');
}
