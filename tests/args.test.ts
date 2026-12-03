import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseToolArgs } from '../src/harness/args.ts';
import { validateArgs, type JsonSchema } from '../src/harness/validate.ts';

test('JSON valide : aucune reparation necessaire', () => {
  const parsed = parseToolArgs('{"path":"a.txt","limit":3}');
  assert.equal(parsed.ok, true);
  if (parsed.ok) {
    assert.deepEqual(parsed.value, { path: 'a.txt', limit: 3 });
    assert.equal(parsed.repaired, false);
  }
});

test('arguments vides = objet vide', () => {
  const parsed = parseToolArgs('');
  assert.equal(parsed.ok, true);
  if (parsed.ok) assert.deepEqual(parsed.value, {});
});

test('fence markdown et virgule finale sont reparees', () => {
  const parsed = parseToolArgs('```json\n{"path":"a.txt",}\n```');
  assert.equal(parsed.ok, true);
  if (parsed.ok) {
    assert.deepEqual(parsed.value, { path: 'a.txt' });
    assert.equal(parsed.repaired, true);
  }
});

test('guillemets simples acceptes quand il n y a aucun guillemet double', () => {
  const parsed = parseToolArgs("{'path':'a.txt'}");
  assert.equal(parsed.ok, true);
  if (parsed.ok) assert.deepEqual(parsed.value, { path: 'a.txt' });
});

test('JSON irreparable : erreur explicite renvoyee au modele', () => {
  const parsed = parseToolArgs('{"path": ');
  assert.equal(parsed.ok, false);
  if (!parsed.ok) assert.match(parsed.error, /arguments JSON invalides/);
});

test('un tableau JSON n est pas un objet d arguments', () => {
  assert.equal(parseToolArgs('[1,2]').ok, false);
});

const schema: JsonSchema = {
  type: 'object',
  properties: { path: { type: 'string' }, limit: { type: 'integer' }, all: { type: 'boolean' } },
  required: ['path'],
};

test('validateArgs accepte un objet conforme', () => {
  assert.deepEqual(validateArgs(schema, { path: 'a', limit: 2, all: true }), []);
});

test('validateArgs signale les champs requis et les mauvais types', () => {
  assert.deepEqual(validateArgs(schema, {}), ['champ requis manquant: "path"']);
  assert.deepEqual(validateArgs(schema, { path: 3 }), ['champ "path": attendu string, recu number']);
  assert.deepEqual(validateArgs(schema, { path: 'a', limit: 1.5 }), ['champ "limit": attendu integer, recu number']);
  assert.deepEqual(validateArgs(schema, 'nope'), ['les arguments doivent etre un objet JSON']);
});

test('validateArgs respecte les enums', () => {
  const withEnum: JsonSchema = { type: 'object', properties: { mode: { type: 'string', enum: ['a', 'b'] } } };
  assert.deepEqual(validateArgs(withEnum, { mode: 'c' }), ['champ "mode": valeur hors enum (a | b)']);
});
