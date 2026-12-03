/**
 * COUCHE 3 (support) — Validation minimale des arguments d'outil.
 *
 * Pourquoi valider alors que le modele "sait" ? Parce que les arguments viennent
 * d'un modele : types faux, champ manquant, valeur hallucinee. Mieux vaut une
 * erreur explicite renvoyee au modele qu'un crash du harness ou, pire, une
 * ecriture de fichier avec un chemin undefined.
 */

export type JsonSchema = {
  type?: 'string' | 'number' | 'integer' | 'boolean' | 'object' | 'array';
  description?: string;
  properties?: Record<string, JsonSchema>;
  required?: string[];
  items?: JsonSchema;
  enum?: unknown[];
  default?: unknown;
};

/** Retourne la liste des problemes (vide = valide). */
export function validateArgs(schema: JsonSchema, args: unknown): string[] {
  const errors: string[] = [];
  if (schema.type === 'object') {
    if (args === null || typeof args !== 'object' || Array.isArray(args)) {
      return ['les arguments doivent etre un objet JSON'];
    }
    const obj = args as Record<string, unknown>;
    for (const key of schema.required ?? []) {
      if (obj[key] === undefined) errors.push(`champ requis manquant: "${key}"`);
    }
    for (const [key, sub] of Object.entries(schema.properties ?? {})) {
      const value = obj[key];
      if (value === undefined) continue;
      if (!matchesType(sub.type, value)) {
        errors.push(`champ "${key}": attendu ${sub.type}, recu ${typeOf(value)}`);
      } else if (sub.enum && !sub.enum.includes(value)) {
        errors.push(`champ "${key}": valeur hors enum (${sub.enum.join(' | ')})`);
      }
    }
  }
  return errors;
}

function typeOf(value: unknown): string {
  if (Array.isArray(value)) return 'array';
  if (value === null) return 'null';
  return typeof value;
}

function matchesType(type: JsonSchema['type'], value: unknown): boolean {
  switch (type) {
    case undefined:
      return true;
    case 'integer':
      return typeof value === 'number' && Number.isInteger(value);
    case 'number':
      return typeof value === 'number' && Number.isFinite(value);
    case 'array':
      return Array.isArray(value);
    case 'object':
      return value !== null && typeof value === 'object' && !Array.isArray(value);
    default:
      return typeof value === type;
  }
}
