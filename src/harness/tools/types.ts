/**
 * COUCHE 3 — Le contrat d'un outil, et le garde-fou de chemins.
 *
 * Le "sandbox" de chemins n'est PAS une securite : c'est une protection contre
 * les erreurs de bonne foi (le modele ecrit `../../etc/passwd` parce qu'il a mal
 * lu un chemin). La vraie securite, c'est la couche permissions (couche 9).
 */

import { isAbsolute, relative, resolve, sep } from 'node:path';

import type { IoGuard } from '../io.ts';

export type ToolContext = {
  cwd: string;
  signal?: AbortSignal;
  /** Au-dela, la sortie est tronquee (sinon un `ls -R` mange tout le contexte). */
  maxOutputChars: number;
  /** Compteur d'écritures disque : les outils write/edit le consultent et l'alimentent. */
  io?: IoGuard;
  /** Hook du log de session : l'outil bash y rapporte chaque commande executee. */
  onBash?: (rec: { cmd: string; code: number | null; ms: number; outBytes: number; timedOut: boolean }) => void;
};

export type ToolResult = {
  content: string;
  isError?: boolean;
  /** Metadonnees libres, non envoyees au modele (logs, UI). */
  meta?: Record<string, unknown>;
};

export type Tool = {
  name: string;
  description: string;
  parameters: Record<string, unknown>;
  /** true = lecture seule ; sert au preset de permissions et a la documentation. */
  readOnly: boolean;
  run(args: Record<string, unknown>, ctx: ToolContext): Promise<ToolResult>;
};

/** Empeche toute sortie de l'arborescence de travail. */
export function resolveInside(cwd: string, input: unknown, label = 'path'): string {
  if (typeof input !== 'string' || input.length === 0) {
    throw new Error(`${label} doit etre une chaine non vide`);
  }
  const root = resolve(cwd);
  const target = isAbsolute(input) ? resolve(input) : resolve(root, input);
  const rel = relative(root, target);
  const escapes = rel.startsWith('..') || isAbsolute(rel);
  const sameRoot = normalizeCase(target) === normalizeCase(root);
  if (escapes && !sameRoot) {
    throw new Error(`${label} sort du repertoire de travail: ${input}`);
  }
  return target;
}

function normalizeCase(p: string): string {
  return process.platform === 'win32' ? p.toLowerCase() : p;
}

/** Affichage relatif et court dans les resultats d'outils. */
export function displayPath(cwd: string, absolute: string): string {
  const rel = relative(resolve(cwd), absolute);
  return rel === '' ? '.' : rel.split(sep).join('/');
}

export function truncate(text: string, maxChars: number, note = 'sortie tronquee'): string {
  if (text.length <= maxChars) return text;
  const kept = text.slice(0, maxChars);
  const omitted = text.length - maxChars;
  return `${kept}\n\n[... ${note} : ${omitted} caracteres omis ...]`;
}
