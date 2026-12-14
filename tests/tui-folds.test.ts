import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { FOLD_CLOSE, FOLD_OPEN, REGION_CLOSE, REGION_OPEN, REGION_REPLACE_END, stripAnsi } from '../src/cli/ansi.ts';
import { Transcript } from '../src/cli/tui.ts';
import { buildFrame, initialState, reduce, FOLD_AUTO_LINES, type TuiState } from '../src/cli/tui-model.ts';
import { hasMarkdown, renderMarkdownAnsi } from '../src/cli/markdown.ts';
import { SessionStore } from '../src/harness/session.ts';

const OPTS = { commands: [], page: 5, paletteTop: 99, paletteCount: 0 };

test('Transcript : les marqueurs de fold embarqués sont consommés et taguent le bloc', () => {
  const t = new Transcript(80);
  t.write('avant\n');
  // Le renderer émet le close collé au texte précédent : "texte\u0002r\u0002"
  t.write(`${FOLD_OPEN}t1${FOLD_OPEN}\nligne1\nligne2\nligne3\nfin${FOLD_CLOSE}t1${FOLD_CLOSE}\napres\n`);
  const v = t.view();
  assert.deepEqual(v.lines.map(stripAnsi), ['avant', '', 'ligne1', 'ligne2', 'ligne3', 'fin', 'apres', '']);
  assert.equal(v.folds.length, 1);
  assert.deepEqual(v.folds[0], { id: 't1', from: 2, to: 6 });
});

test('buildFrame : un bloc long est replié à sa position, avec mention de la troncature', () => {
  const t = new Transcript(80);
  t.write('debut\n');
  t.write(`${FOLD_OPEN}t1${FOLD_OPEN}\n`);
  for (let i = 0; i < FOLD_AUTO_LINES + 3; i += 1) t.write(`sortie ${i}\n`);
  t.write('[... sortie tronquée : 25000 caracteres omis ...]\n');
  t.write(`${FOLD_CLOSE}t1${FOLD_CLOSE}\n`);
  t.write('fin du transcript\n');
  const v = t.view();
  const frame = buildFrame({
    transcript: v.lines,
    folds: v.folds,
    state: initialState(),
    status: ['default'],
    items: null,
    cols: 80,
    rows: 14,
  });
  const text = stripAnsi(frame.lines.join('\n'));
  assert.match(text, /clic pour déplier/);
  assert.match(text, /sortie tronquée/);
  assert.ok(!text.includes('sortie 5'), 'les lignes internes sont cachées quand replié');
  // Le résumé est à la position du bloc (ligne 2 : "debut", "", puis le bloc),
  // pas à la fin.
  assert.match(stripAnsi(frame.lines[0]), /debut/);
  assert.match(stripAnsi(frame.lines[2]), /clic pour déplier/);
  assert.match(stripAnsi(frame.lines[3]), /fin du transcript/);
  assert.equal(frame.foldRows.size, 1);
  assert.equal(frame.foldRows.get(2), 't1');
});

test('clic sur une ligne repliée la déplie', () => {
  const t = new Transcript(80);
  t.write(`${FOLD_OPEN}t9${FOLD_OPEN}\n`);
  for (let i = 0; i < 10; i += 1) t.write(`l${i}\n`);
  t.write(`${FOLD_CLOSE}t9${FOLD_CLOSE}\n`);
  const v = t.view();
  let state: TuiState = initialState();
  const mk = () => buildFrame({ transcript: v.lines, folds: v.folds, state, status: ['m'], items: null, cols: 80, rows: 20 });
  let frame = mk();
  const row = [...frame.foldRows.keys()][0];
  const r = reduce(state, { name: 'click', x: 1, y: row + 1 }, { ...OPTS, foldRows: frame.foldRows, rowMap: frame.rowMap });
  state = r.state;
  frame = mk();
  assert.equal(frame.foldRows.size, 0, 'déplié : plus de ligne de fold');
  assert.ok(stripAnsi(frame.lines.join('\n')).includes('l5'), 'le contenu réapparaît à sa place');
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
  r = reduce(state, { name: 'char', text: 'a' }, opts);
  assert.equal(r.state.selection, null);
});

test('expandSelection élargit à la ligne logique complète (wrappée)', () => {
  const t = new Transcript(20); // étroit : les lignes wrappent
  t.write('une tres longue ligne qui wrappe sur plusieurs lignes\n');
  t.write('courte\n');
  const v = t.view();
  assert.ok(v.lines.length > 2, 'la longue ligne est wrappée');
  const exp = t.expandSelection(1, 1); // au milieu du wrap
  assert.equal(exp.from, 0);
  // toute la première raw line = toutes ses lignes wrappées (avant "courte" et la queue vide)
  assert.equal(exp.to, v.lines.length - 3);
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

test('buildFrame : la notice apparaît dans la barre d\'état, pas dans le transcript', () => {
  const t = new Transcript(80);
  t.write('texte\n');
  const v = t.view();
  const state = { ...initialState(), notice: { text: 'copié 3 ligne(s)', until: Date.now() + 2000 } };
  const frame = buildFrame({ transcript: v.lines, folds: v.folds, state, status: ['default'], items: null, cols: 80, rows: 6 });
  assert.match(stripAnsi(frame.lines[5]), /copié 3 ligne\(s\)/);
  assert.ok(!stripAnsi(frame.lines.slice(0, 5).join('\n')).includes('copié'), 'pas dans le transcript');
});

test('Transcript : une région markdown est remplacée par le rendu', () => {
  const t = new Transcript(80);
  t.write('avant\n');
  t.write(`${REGION_OPEN}\n`);
  t.write('# Titre\n- item un\n- item deux\n');
  t.write(`${REGION_CLOSE}\n`);
  t.write(`# Titre\n${paintBold('• item un')}\n- item deux\n`);
  t.write(`${REGION_REPLACE_END}\n`);
  t.write('apres\n');
  const v = t.view();
  const text = v.lines.map(stripAnsi).join('\n');
  assert.ok(!text.includes('- item un'), 'le brut est remplacé');
  assert.ok(text.includes('• item un'), 'le rendu markdown est là');
  assert.ok(text.includes('avant') && text.includes('apres'));
});

function paintBold(s: string): string {
  return s;
}

test('markdown : hasMarkdown et renderMarkdownAnsi', () => {
  assert.equal(hasMarkdown('texte plain sans rien'), false);
  assert.equal(hasMarkdown('## Titre\ndu texte'), true);
  assert.equal(hasMarkdown('```js\ncode\n```'), true);
  const out = renderMarkdownAnsi('# Hello\n\n- a\n- b\n\n```py\nprint(1)\n```\n');
  const flat = stripAnsi(out.join('\n'));
  assert.match(flat, /Hello/);
  assert.match(flat, /• a/);
  assert.match(flat, /print\(1\)/);
  assert.ok(out.some((l) => l.includes('48;5;236')), 'le bloc de code a un fond');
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
});
