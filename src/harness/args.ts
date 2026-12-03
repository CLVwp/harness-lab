/**
 * COUCHE 4 (support) — Parsing et reparation des arguments d'outil.
 *
 * Les modeles produisent du JSON *presque* valide : fences Markdown, virgules
 * finales, guillemets simples, arguments parfois vides. Plutot que de crasher
 * (ou de perdre le tour), on tente une reparation ; en cas d'echec on renvoie
 * l'erreur AU MODELE, qui corrige tres bien lui-meme au tour suivant.
 */

export type ParsedArgs =
  | { ok: true; value: Record<string, unknown>; repaired: boolean }
  | { ok: false; error: string };

export function parseToolArgs(raw: string): ParsedArgs {
  const trimmed = raw.trim();
  if (trimmed === '') return { ok: true, value: {}, repaired: true };

  const direct = tryParse(trimmed);
  if (direct) return { ok: true, value: direct, repaired: false };

  const repairedText = repair(trimmed);
  if (repairedText !== trimmed) {
    const parsed = tryParse(repairedText);
    if (parsed) return { ok: true, value: parsed, repaired: true };
  }

  return {
    ok: false,
    error: `arguments JSON invalides: ${snippet(trimmed)}. Renvoyer un objet JSON valide.`,
  };
}

function tryParse(text: string): Record<string, unknown> | null {
  try {
    const value: unknown = JSON.parse(text);
    if (value && typeof value === 'object' && !Array.isArray(value)) return value as Record<string, unknown>;
    return null;
  } catch {
    return null;
  }
}

function repair(text: string): string {
  let next = text;
  // ```json { ... } ```
  const fence = /^```(?:json)?\s*([\s\S]*?)\s*```$/i.exec(next);
  if (fence) next = fence[1];
  // Virgules finales.
  next = next.replace(/,\s*([}\]])/g, '$1');
  // Guillemets simples autour des cles/valeurs simples.
  if (!next.includes('"')) next = next.replace(/'/g, '"');
  return next.trim();
}

function snippet(text: string): string {
  return text.length > 120 ? `${text.slice(0, 120)}...` : text;
}
