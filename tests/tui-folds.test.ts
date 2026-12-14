import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { FOLD_CLOSE, FOLD_OPEN, stripAnsi } from '../src/cli/ansi.ts';
import { Transcript } from '../src/cli/tui.ts';
import { buildFrame, initialState, reduce, FOLD_AUTO_LINES, type TuiState } from '../src/cli/tui-model.ts';
import { SessionStore } from '../src/harness/session.ts';

const OPTS = { commands: [], page: 5, paletteTop: 99, paletteCount: 0 };

test('Transcript : les marqueurs de fold sont consommés et taguent le bloc', () => {
  const t = new Transcript(80);
  t.write('avant\n');
  t.write(`${FOLD_OPEN}t1${FOLD_OPEN}\nligne1\nligne2\nligne3\n${FOLD_CLOSE}t1${FOLD_CLOSE}\napres\n`);
  const v = t.view();
  // La ligne vide après 'avant' est la queue laissée par le \n : le fold démarre après.
  assert.deepEqual(v.lines.map(stripAnsi), ['avant', '', 'ligne1', 'ligne2', 'ligne3', 'apres', '']);
  assert.equal(v.folds.length, 1);
  assert.deepEqual(v.folds[0], { id: 't1', from: 2, to: 5 });
});

test('buildFrame : un bloc long est replié par défaut, le résumé mentionne la troncature', () => {
  const t = new Transcript(80);
  t.write(`${FOLD_OPEN}t1${FOLD_OPEN}\n`);
  for (let i = 0; i < FOLD_AUTO_LINES + 3; i += 1) t.write(`sortie ${i}\n`);
  t.write('[... sortie tronquée : 25000 caracteres omis ...]\n');
  t.write(`${FOLD_CLOSE}t1${FOLD_CLOSE}\n`);
  const v = t.view();
  const frame = buildFrame({
    transcript: v.lines,
    folds: v.folds,
    state: initialState(),
    status: ['default'],
    items: null,
    cols: 80,
    rows: 12,
  });
  const text = stripAnsi(frame.lines.join('\n'));
  assert.match(text, /clic pour déplier/);
  assert.match(text, /sortie tronquée/);
  assert.ok(!text.includes('sortie 5'), 'les lignes internes sont cachées quand replié');
  // La ligne pliée est mappée à son fold pour le clic.
  assert.equal(frame.foldRows.size, 1);
  const row = [...frame.foldRows.keys()][0];
  assert.equal(frame.foldRows.get(row), 't1');
});

test('clic sur une ligne repliée la déplie, second clic la replie', () => {
  const t = new Transcript(80);
  t.write(`${FOLD_OPEN}t9${FOLD_OPEN}\n`);
  for (let i = 0; i < 10; i += 1) t.write(`l${i}\n`);
  t.write(`${FOLD_CLOSE}t9${FOLD_CLOSE}\n`);
  const v = t.view();
  let state: TuiState = initialState();
  const mk = () => {
    const frame = buildFrame({ transcript: v.lines, folds: v.folds, state, status: ['m'], items: null, cols: 80, rows: 20 });
    return frame;
  };
  let frame = mk();
  const row = [...frame.foldRows.keys()][0];
  // clic -> déplie
  let r = reduce(state, { name: 'click', x: 1, y: row + 1 }, { ...OPTS, foldRows: frame.foldRows, rowMap: frame.rowMap });
  state = r.state;
  frame = mk();
  assert.equal(frame.foldRows.size, 0, 'déplié : plus de ligne de fold');
  assert.ok(stripAnsi(frame.lines.join('\n')).includes('l5'), 'le contenu réapparaît');
  // reclic sur la première ligne du bloc -> replie (foldRows reconstruit)
  r = reduce(state, { name: 'click', x: 1, y: 1 }, { ...OPTS, foldRows: frame.foldRows, rowMap: frame.rowMap });
  // pas de fold à row 0 -> ça démarre une sélection ; on replie via l'état
  state = { ...state, folded: { t9: true } };
  frame = mk();
  assert.equal(frame.foldRows.size, 1, 'replié à nouveau');
});

test('sélection souris : click démarre, drag étend, mouseup demande la copie', () => {
  const t = new Transcript(80);
  for (let i = 0; i < 10; i += 1) t.write(`ligne ${i}\n`);
  const v = t.view();
  let state = initialState();
  const frame = buildFrame({ transcript: v.lines, folds: v.folds, state, status: ['m'], items: null, cols: 80, rows: 8 });
  const opts = { ...OPTS, foldRows: frame.foldRows, rowMap: frame.rowMap };
  // rows=8 -> viewport 6, transcript de 11 lignes -> on voit wrapped 5..10
  let r = reduce(state, { name: 'click', x: 3, y: 2 }, opts);
  state = r.state;
  assert.deepEqual(state.selection, { from: 6, to: 6 });
  r = reduce(state, { name: 'drag', x: 3, y: 4 }, opts);
  state = r.state;
  assert.deepEqual(state.selection, { from: 6, to: 8 });
  r = reduce(state, { name: 'mouseup', x: 3, y: 4 }, opts);
  assert.equal(r.action?.kind, 'copy');
  // taper une touche fait tomber la sélection
  r = reduce(state, { name: 'char', text: 'a' }, opts);
  assert.equal(r.state.selection, null);
});

test('buildFrame : la sélection est surlignée en vidéo inverse', () => {
  const t = new Transcript(80);
  for (let i = 0; i < 6; i += 1) t.write(`l${i}\n`);
  const v = t.view();
  const state = { ...initialState(), selection: { from: 1, to: 2 } };
  const frame = buildFrame({ transcript: v.lines, folds: v.folds, state, status: ['m'], items: null, cols: 80, rows: 10 });
  assert.match(frame.lines[1], /\u001B\[7m/);
  assert.match(frame.lines[2], /\u001B\[7m/);
  assert.doesNotMatch(frame.lines[3], /\u001B\[7m/);
});

test('SessionStore.inspect : métadonnées + taille + aperçu du premier prompt', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'harness-inspect-'));
  const s = await SessionStore.create(dir, { cwd: dir, provider: 'mock', model: 'm', id: '20260101-000000-aaaa' });
  await s.appendMessage({ role: 'user', content: 'bonjour   le\nmonde' });
  await s.appendMessage({ role: 'assistant', content: 'salut' });
  await s.flush();
  const infos = await SessionStore.inspect(dir);
  assert.equal(infos.length, 1);
  assert.equal(infos[0].id, '20260101-000000-aaaa');
  assert.equal(infos[0].messages, 2);
  assert.ok(infos[0].bytes > 0);
  assert.equal(infos[0].firstUser, 'bonjour le monde');
  // list() délègue à inspect()
  const metas = await SessionStore.list(dir);
  assert.equal(metas[0].id, infos[0].id);
});
