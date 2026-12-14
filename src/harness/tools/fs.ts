/**
 * COUCHE 3 — Outils fichiers : les plus utilises par un agent de code.
 *
 * Detail pedagogique : `read_file` renvoie des numeros de ligne. Un LLM se
 * repere beaucoup mieux dans un fichier numerote, et ca permet a `edit_file`
 * de cibler une zone precise avec du texte exact.
 */

import { mkdir, readFile, readdir, rename, rm, stat, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import type { Tool, ToolContext, ToolResult } from './types.ts';
import { displayPath, resolveInside, truncate } from './types.ts';

function num(value: unknown, fallback: number): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback;
}

/**
 * Écriture atomique : fichier temporaire dans le même répertoire puis rename.
 * Un crash entre les deux laisse l'ancien fichier intact, jamais un fichier
 * à moitié écrit. Le compteur I/O n'est alimenté qu'après le rename réussi.
 */
async function writeAtomic(file: string, content: string, ctx: ToolContext): Promise<number> {
  const bytes = Buffer.byteLength(content, 'utf8');
  const tmp = `${file}.tmp-${process.pid}`;
  await writeFile(tmp, content, 'utf8');
  await rename(tmp, file);
  ctx.io?.recordWrite(file, bytes);
  return bytes;
}

/**
 * Refuse l'écriture si le rate-limit par fichier/tour est atteint : c'est le
 * frein qui casse une boucle edit -> relecture -> edit infinie sur un gros
 * fichier (write amplification, usure SSD).
 */
function rateLimitHit(ctx: ToolContext, file: string): string | null {
  if (!ctx.io?.rateLimited(file)) return null;
  return (
    `rate-limit I/O atteint sur ${displayPath(ctx.cwd, file)} pour ce tour. ` +
    'Relis le fichier et fais un seul edit qui regroupe tous les changements.'
  );
}

export const readFileTool: Tool = {
  name: 'read_file',
  description:
    'Lit un fichier texte du projet. Renvoie le contenu avec numeros de ligne. Utiliser offset/limit pour les gros fichiers.',
  readOnly: true,
  parameters: {
    type: 'object',
    properties: {
      path: { type: 'string', description: 'Chemin relatif au repertoire de travail' },
      offset: { type: 'integer', description: 'Premiere ligne (0-indexee), defaut 0' },
      limit: { type: 'integer', description: 'Nombre de lignes max, defaut 400' },
    },
    required: ['path'],
  },
  async run(args, ctx): Promise<ToolResult> {
    const file = resolveInside(ctx.cwd, args.path);
    const info = await stat(file);
    if (info.isDirectory()) return { content: `${args.path} est un repertoire, utiliser list_dir`, isError: true };
    if (info.size > 2_000_000) {
      return { content: `fichier trop gros (${info.size} octets), utiliser offset/limit`, isError: true };
    }
    const raw = await readFile(file, 'utf8');
    const lines = raw.split('\n');
    const offset = Math.max(0, num(args.offset, 0));
    const limit = Math.max(1, num(args.limit, 400));
    const slice = lines.slice(offset, offset + limit);
    const width = String(offset + slice.length).length;
    const body = slice
      .map((line, i) => `${String(offset + i + 1).padStart(width, ' ')}| ${line}`)
      .join('\n');
    const more = offset + slice.length < lines.length
      ? `\n[... ${lines.length - offset - slice.length} lignes restantes, relancer avec offset=${offset + slice.length} ...]`
      : '';
    return {
      content: truncate(`${displayPath(ctx.cwd, file)} (${lines.length} lignes)\n${body}${more}`, ctx.maxOutputChars),
      meta: { path: displayPath(ctx.cwd, file), lines: lines.length },
    };
  },
};

export const writeFileTool: Tool = {
  name: 'write_file',
  description: 'Ecrit un fichier entier (cree les repertoires manquants). Ecraser un fichier existant remplace tout son contenu.',
  readOnly: false,
  parameters: {
    type: 'object',
    properties: {
      path: { type: 'string', description: 'Chemin relatif du fichier a ecrire' },
      content: { type: 'string', description: 'Contenu complet du fichier' },
    },
    required: ['path', 'content'],
  },
  async run(args, ctx) {
    const file = resolveInside(ctx.cwd, args.path);
    if (typeof args.content !== 'string') return { content: 'content doit etre une chaine', isError: true };
    const blocked = rateLimitHit(ctx, file);
    if (blocked) return { content: blocked, isError: true };
    // No-op : contenu identique -> zero écriture disque (protection SSD).
    try {
      if ((await readFile(file, 'utf8')) === args.content) {
        ctx.io?.recordNoop(file);
        return {
          content: `${displayPath(ctx.cwd, file)} inchange (contenu identique, rien d'ecrit sur le disque)`,
          meta: { path: displayPath(ctx.cwd, file), noop: true },
        };
      }
    } catch {
      // fichier absent : on va le creer.
    }
    await mkdir(dirname(file), { recursive: true });
    const bytes = await writeAtomic(file, args.content, ctx);
    return {
      content: `ecrit ${displayPath(ctx.cwd, file)} (${bytes} octets)`,
      meta: { path: displayPath(ctx.cwd, file) },
    };
  },
};

export const editFileTool: Tool = {
  name: 'edit_file',
  description:
    'Remplace un extrait exact de texte dans un fichier. old_string doit apparaitre exactement une fois (sinon erreur). Pour tout remplacer, replace_all=true.',
  readOnly: false,
  parameters: {
    type: 'object',
    properties: {
      path: { type: 'string' },
      old_string: { type: 'string', description: 'Texte exact a remplacer, espaces et indentation compris' },
      new_string: { type: 'string', description: 'Texte de remplacement (peut etre vide pour supprimer)' },
      replace_all: { type: 'boolean', description: 'Remplacer toutes les occurrences, defaut false' },
    },
    required: ['path', 'old_string', 'new_string'],
  },
  async run(args, ctx) {
    const file = resolveInside(ctx.cwd, args.path);
    const oldString = String(args.old_string ?? '');
    const newString = String(args.new_string ?? '');
    if (oldString.length === 0) return { content: 'old_string ne peut pas etre vide', isError: true };

    const current = await readFile(file, 'utf8');
    const occurrences = current.split(oldString).length - 1;
    if (occurrences === 0) {
      return {
        content: `old_string introuvable dans ${displayPath(ctx.cwd, file)}. Relire le fichier avant de reessayer.`,
        isError: true,
      };
    }
    const replaceAll = args.replace_all === true;
    if (occurrences > 1 && !replaceAll) {
      return {
        content: `old_string apparait ${occurrences} fois dans ${displayPath(ctx.cwd, file)} ; ajouter du contexte ou utiliser replace_all=true`,
        isError: true,
      };
    }
    const next = replaceAll ? current.split(oldString).join(newString) : current.replace(oldString, newString);
    if (next === current) {
      ctx.io?.recordNoop(file);
      return {
        content: `${displayPath(ctx.cwd, file)} inchange (remplacement identique, rien d'ecrit sur le disque)`,
        meta: { path: displayPath(ctx.cwd, file), noop: true },
      };
    }
    const blocked = rateLimitHit(ctx, file);
    if (blocked) return { content: blocked, isError: true };
    await writeAtomic(file, next, ctx);
    return {
      content: `modifie ${displayPath(ctx.cwd, file)} (${replaceAll ? occurrences : 1} remplacement(s))`,
      meta: { path: displayPath(ctx.cwd, file), occurrences },
    };
  },
};

export const listDirTool: Tool = {
  name: 'list_dir',
  description: 'Liste un repertoire (recursif, profondeur limitee). Ignore node_modules, .git et les dossiers de build.',
  readOnly: true,
  parameters: {
    type: 'object',
    properties: {
      path: { type: 'string', description: 'Repertoire relatif, defaut "."' },
      depth: { type: 'integer', description: 'Profondeur max, defaut 2' },
    },
  },
  async run(args, ctx) {
    const dir = resolveInside(ctx.cwd, args.path ?? '.');
    const depth = Math.max(0, Math.min(6, num(args.depth, 2)));
    const skip = new Set(['node_modules', '.git', '.harness', 'dist', 'build', 'target', '__pycache__', '.venv']);
    const lines: string[] = [];
    const root = resolveInside(ctx.cwd, '.');
    const rel = displayPath(root, dir);
    lines.push(rel === '.' ? './' : `${rel}/`);

    async function walk(current: string, level: number): Promise<void> {
      if (level > depth || lines.length > 400) return;
      const entries = await readdir(current, { withFileTypes: true });
      entries.sort((a, b) => Number(b.isDirectory()) - Number(a.isDirectory()) || a.name.localeCompare(b.name));
      for (const entry of entries) {
        if (skip.has(entry.name)) continue;
        const indent = '  '.repeat(level);
        if (entry.isDirectory()) {
          lines.push(`${indent}${entry.name}/`);
          await walk(join(current, entry.name), level + 1);
        } else {
          lines.push(`${indent}${entry.name}`);
        }
        if (lines.length > 400) {
          lines.push('[... listing tronque ...]');
          return;
        }
      }
    }

    await walk(dir, 1);
    return { content: truncate(lines.join('\n'), ctx.maxOutputChars), meta: { entries: lines.length } };
  },
};

export const deleteFileTool: Tool = {
  name: 'delete_file',
  description: 'Supprime un fichier (pas un repertoire). Action irreversible : a utiliser avec parcimonie.',
  readOnly: false,
  parameters: {
    type: 'object',
    properties: { path: { type: 'string' } },
    required: ['path'],
  },
  async run(args, ctx) {
    const file = resolveInside(ctx.cwd, args.path);
    const info = await stat(file);
    if (info.isDirectory()) return { content: 'delete_file ne supprime pas les repertoires', isError: true };
    await rm(file);
    return { content: `supprime ${displayPath(ctx.cwd, file)}` };
  },
};
