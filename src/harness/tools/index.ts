/**
 * COUCHE 3 (registre) — Le pont entre "outils du harness" et "tools JSON du provider".
 *
 * Un seul endroit pour : la liste envoyee au modele, la recherche par nom,
 * et le refus des doublons (deux outils du meme nom = dispatch imprevisible).
 */

import type { ToolSpec } from '../../core/types.ts';
import { bashTool } from './bash.ts';
import { deleteFileTool, editFileTool, listDirTool, readFileTool, writeFileTool } from './fs.ts';
import { globTool, grepTool } from './search.ts';
import type { Tool } from './types.ts';

export function createDefaultTools(): Tool[] {
  return [readFileTool, writeFileTool, editFileTool, deleteFileTool, listDirTool, globTool, grepTool, bashTool];
}

export type ToolRegistry = {
  tools: Tool[];
  get(name: string): Tool | undefined;
  names(): string[];
  specs(): ToolSpec[];
};

export function createToolRegistry(tools: Tool[]): ToolRegistry {
  const byName = new Map<string, Tool>();
  for (const tool of tools) {
    if (byName.has(tool.name)) throw new Error(`outil duplique: ${tool.name}`);
    byName.set(tool.name, tool);
  }
  return {
    tools,
    get: (name) => byName.get(name),
    names: () => [...byName.keys()],
    specs: () =>
      tools.map((t) => ({ name: t.name, description: t.description, parameters: t.parameters })),
  };
}

export type { Tool, ToolContext, ToolResult } from './types.ts';
export { displayPath, resolveInside, truncate } from './types.ts';
