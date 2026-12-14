/**
 * COUCHE 3 — Recherche dans le code : glob + grep maison.
 *
 * Pas de dependance : un parcours d'arborescence borne + une conversion
 * glob -> RegExp suffisent pour 95 % des besoins d'un agent de code.
 * Le point important est le BORNAGE (nombre de fichiers, taille, resultats) :
 * un outil qui renvoie 50 000 lignes detruit le contexte (cf. couche 6).
 */

import { readdir, readFile, stat } from 'node:fs/promises';
import type { Dirent } from 'node:fs';
import { join, relative, sep } from 'node:path';
import type { Tool } from './types.ts';
import { displayPath, resolveInside, truncate } from './types.ts';

const SKIP_DIRS = new Set([
  'node_modules', '.git', '.harness', 'dist', 'build', 'target', '__pycache__',
  '.venv', 'venv', '.next', '.cache', 'coverage', '.idea', '.vscode',
]);

const BINARY_EXT = new Set([
  '.png', '.jpg', '.jpeg', '.gif', '.webp', '.ico', '.pdf', '.zip', '.gz', '.7z',
  '.exe', '.dll', '.so', '.dylib', '.bin', '.woff', '.woff2', '.ttf', '.mp4', '.mp3',
  '.sqlite', '.db', '.class', '.jar', '.wasm', '.lock',
]);

export function globToRegExp(pattern: string): RegExp {
  let out = '';
  for (let i = 0; i < pattern.length; i += 1) {
    const c = pattern[i];
    if (c === '*') {
      if (pattern[i + 1] === '*') {
        out += '.*';
        i += 1;
        if (pattern[i + 1] === '/') i += 1;
      } else {
        out += '[^/]*';
      }
    } else if (c === '?') {
      out += '[^/]';
    } else if ('.+^${}()|[]\\'.includes(c)) {
      out += `\\${c}`;
    } else {
      out += c;
    }
  }
  return new RegExp(`^${out}$`);
}

export type WalkOptions = {
  /** Filtre d'inclusion, ex: "**\/*.ts". */
  glob?: string;
  maxFiles?: number;
  maxFileBytes?: number;
  signal?: AbortSignal;
};

const globCache = new Map<string, RegExp>();
function matcher(pattern: string | undefined): RegExp | undefined {
  if (!pattern) return undefined;
  let re = globCache.get(pattern);
  if (!re) {
    re = globToRegExp(pattern);
    globCache.set(pattern, re);
  }
  return re;
}

/** Parcours borne : renvoie des chemins absolus de fichiers texte. */
export async function walkFiles(root: string, opts: WalkOptions = {}): Promise<string[]> {
  const re = matcher(opts.glob);
  const maxFiles = opts.maxFiles ?? 2000;
  const maxFileBytes = opts.maxFileBytes ?? 1_000_000;
  const found: string[] = [];

  async function walk(dir: string): Promise<void> {
    if (found.length >= maxFiles) return;
    opts.signal?.throwIfAborted();
    // encoding 'utf8' -> Dirent<string> : sinon `name` est un Buffer dans les @types/node recents.
    let entries: Dirent<string>[];
    try {
      entries = await readdir(dir, { withFileTypes: true, encoding: 'utf8' });
    } catch {
      return;
    }
    for (const entry of entries) {
      if (found.length >= maxFiles) return;
      if (entry.isDirectory()) {
        if (SKIP_DIRS.has(entry.name)) continue;
        await walk(join(dir, entry.name));
        continue;
      }
      if (!entry.isFile()) continue;
      const abs = join(dir, entry.name);
      const rel = relative(root, abs).split(sep).join('/');
      if (re && !re.test(rel)) continue;
      const ext = entry.name.slice(entry.name.lastIndexOf('.')).toLowerCase();
      if (BINARY_EXT.has(ext)) continue;
      try {
        const info = await stat(abs);
        if (info.size > maxFileBytes) continue;
      } catch {
        continue;
      }
      found.push(abs);
    }
  }

  await walk(root);
  return found;
}

export const globTool: Tool = {
  name: 'glob',
  description:
    'Liste les fichiers correspondant a un motif glob (ex: "src/**/*.ts"). Ignore node_modules, .git, binaires et dossiers de build.',
  readOnly: true,
  parameters: {
    type: 'object',
    properties: {
      pattern: { type: 'string', description: 'Motif glob relatif a la racine, ex "**/*.md"' },
      path: { type: 'string', description: 'Sous-repertoire de depart, defaut "."' },
    },
    required: ['pattern'],
  },
  async run(args, ctx) {
    const root = resolveInside(ctx.cwd, args.path ?? '.');
    const files = await walkFiles(root, { glob: String(args.pattern ?? ''), signal: ctx.signal });
    if (files.length === 0) return { content: 'aucun fichier ne correspond' };
    const list = files.map((f) => displayPath(ctx.cwd, f)).sort();
    return {
      content: truncate(`${list.length} fichier(s)\n${list.join('\n')}`, ctx.maxOutputChars),
      meta: { count: files.length },
    };
  },
};

export const grepTool: Tool = {
  name: 'grep',
  description:
    'Cherche une expression reguliere dans les fichiers du projet et renvoie "chemin:ligne: texte". Filtrable par glob.',
  readOnly: true,
  parameters: {
    type: 'object',
    properties: {
      pattern: { type: 'string', description: 'Expression reguliere JavaScript' },
      path: { type: 'string', description: 'Sous-repertoire de depart, defaut "."' },
      glob: { type: 'string', description: 'Filtre de fichiers, ex "**/*.ts"' },
      case_insensitive: { type: 'boolean', description: 'Ignorer la casse, defaut true' },
      max_results: { type: 'integer', description: 'Nombre max de lignes resultat, defaut 60' },
    },
    required: ['pattern'],
  },
  async run(args, ctx) {
    const root = resolveInside(ctx.cwd, args.path ?? '.');
    const source = String(args.pattern ?? '');
    if (!source) return { content: 'pattern requis', isError: true };
    let re: RegExp;
    try {
      re = new RegExp(source, args.case_insensitive === false ? 'g' : 'gi');
    } catch (err) {
      return { content: `regex invalide: ${(err as Error).message}`, isError: true };
    }
    const maxResults = Math.max(1, Number(args.max_results ?? 60) || 60);

    const files = await walkFiles(root, { glob: args.glob ? String(args.glob) : undefined, signal: ctx.signal });
    const hits: string[] = [];
    let scanned = 0;

    for (const file of files) {
      if (hits.length >= maxResults) break;
      let text: string;
      try {
        text = await readFile(file, 'utf8');
      } catch {
        continue;
      }
      scanned += 1;
      const lines = text.split('\n');
      for (let i = 0; i < lines.length; i += 1) {
        re.lastIndex = 0;
        if (!re.test(lines[i])) continue;
        const snippet = lines[i].length > 220 ? `${lines[i].slice(0, 220)}...` : lines[i];
        hits.push(`${displayPath(ctx.cwd, file)}:${i + 1}: ${snippet}`);
        if (hits.length >= maxResults) break;
      }
    }

    if (hits.length === 0) {
      return { content: `aucune correspondance (${scanned} fichier(s) analysés)` };
    }
    const suffix = hits.length >= maxResults ? `\n[... limite de ${maxResults} resultats atteinte ...]` : '';
    return {
      content: truncate(`${hits.length} correspondance(s)\n${hits.join('\n')}${suffix}`, ctx.maxOutputChars),
      meta: { hits: hits.length, scanned },
    };
  },
};
