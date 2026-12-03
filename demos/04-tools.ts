/**
 * DEMO 4 — Les outils : schema, execution, resultat.
 *
 * Trois choses a retenir :
 *  - le modele ne "voit" pas le code de l'outil, seulement son nom + sa
 *    description + son schema JSON. La description EST l'interface.
 *  - le resultat doit etre du texte borne, pas un objet brut.
 *  - un outil qui echoue renvoie un resultat en erreur, jamais une exception.
 *
 *   node demos/04-tools.ts
 */

import { mkdtemp, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createDefaultTools, createToolRegistry } from '../src/harness/tools/index.ts';
import { validateArgs, type JsonSchema } from '../src/harness/validate.ts';

const tools = createDefaultTools();
const registry = createToolRegistry(tools);

console.log(`--- ${tools.length} outils enregistres ---`);
console.log(registry.names().join(', '));

// Le schema exact envoye au provider (tronque pour la lisibilite).
console.log('\n--- spec envoyee au modele : read_file ---');
console.log(JSON.stringify(registry.specs().find((s) => s.name === 'read_file'), null, 2));

// Un bac a sable pour ne rien ecrire dans le projet.
const cwd = await mkdtemp(join(tmpdir(), 'harness-demo-'));
await writeFile(join(cwd, 'exemple.txt'), 'ligne 1\nligne 2\nligne 3\n', 'utf8');
console.log(`\nbac a sable: ${cwd}`);

const ctx = { cwd, maxOutputChars: 4000 };

console.log('\n--- lecture reussie ---');
const read = await registry.get('read_file')!.run({ path: 'exemple.txt' }, ctx);
console.log(read.content);

console.log('\n--- schema : arguments invalides (c est ici que le modele se corrige) ---');
const readTool = registry.get('read_file')!;
const errors = validateArgs(readTool.parameters as JsonSchema, { path: 42 });
console.log(errors);
const computed = validateArgs(readTool.parameters as JsonSchema, {});
console.log(computed);

console.log('\n--- execution : chemin hors du projet (refus) ---');
const escape = await registry.get('read_file')!.run({ path: '../../etc/passwd' }, ctx).catch((err: Error) => ({
  content: `refuse: ${err.message}`,
  isError: true,
}));
console.log(escape.content);

console.log('\n--- execution : fichier absent ---');
const missing = await registry
  .get('read_file')!
  .run({ path: 'nope.txt' }, ctx)
  .catch((err: Error) => ({ content: `erreur remontee: ${err.message}` }));
console.log(missing.content);

console.log('\nA retenir : une erreur d outil est du TEXTE renvoye au modele. C est la boucle (demo 5) qui l empaquette.');
