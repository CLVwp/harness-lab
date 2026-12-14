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
  assert.deepEqual(frame.foldRows.get(2), { id: 't1', folded: true });
});

test('clic sur une ligne repliée la déplie, un second clic la replie', () => {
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
  assert.ok(stripAnsi(frame.lines.join('\n')).includes('l5'), 'le contenu réapparaît à sa place');
  const firstRow = [...frame.foldRows.keys()][0];
  assert.deepEqual(frame.foldRows.get(firstRow), { id: 't9', folded: false }, 'la 1re ligne reste cliquable');

  // Re-plier : la première ligne du bloc déplié redevient le résumé.
  const again = reduce(state, { name: 'click', x: 1, y: firstRow + 1 }, { ...OPTS, foldRows: frame.foldRows, rowMap: frame.rowMap });
  state = again.state;
  frame = mk();
  assert.ok(!stripAnsi(frame.lines.join('\n')).includes('l5'), 'le bloc se replie');
  assert.deepEqual([...frame.foldRows.values()], [{ id: 't9', folded: true }]);
});

test('buildFrame : le clic sur un fold vise la ligne de vue, même transcript scrollé', () => {
  // 30 lignes avant le bloc : la vue est décalée et un fold indexé en lignes de
  // transcript (au lieu de lignes de vue) tomberait à côté.
  const t = new Transcript(80);
  for (let i = 0; i < 30; i += 1) t.write(`avant ${i}\n`);
  t.write(`${FOLD_OPEN}t3${FOLD_OPEN}\n`);
  for (let i = 0; i < 10; i += 1) t.write(`dedans ${i}\n`);
  t.write(`${FOLD_CLOSE}t3${FOLD_CLOSE}\n`);
  const v = t.view();
  const state = initialState();
  const mk = (s: TuiState) => buildFrame({ transcript: v.lines, folds: v.folds, state: s, status: ['m'], items: null, cols: 80, rows: 12 });
  const frame = mk(state);
  const [row] = [...frame.foldRows.keys()];
  assert.ok(row !== undefined, 'le résumé du bloc est visible');
  assert.match(stripAnsi(frame.lines[row]), /clic pour déplier/, 'la row de fold est bien celle du résumé');

  const clicked = reduce(state, { name: 'click', x: 1, y: row + 1 }, { ...OPTS, foldRows: frame.foldRows, rowMap: frame.rowMap });
  assert.ok(stripAnsi(mk(clicked.state).lines.join('\n')).includes('dedans 5'), 'le bloc cliqué se déplie');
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
  // x est 1-based : colonne 2 de la ligne de vue 6.
  assert.deepEqual(state.selection, { fromRow: 6, fromCol: 2, toRow: 6, toCol: 2 });
  r = reduce(state, { name: 'drag', x: 3, y: 4 }, opts);
  state = r.state;
  assert.deepEqual(state.selection, { fromRow: 6, fromCol: 2, toRow: 8, toCol: 2 });
  r = reduce(state, { name: 'mouseup', x: 3, y: 4 }, opts);
  assert.equal(r.action?.kind, 'copy');
  r = reduce(state, { name: 'char', text: 'a' }, opts);
  assert.equal(r.state.selection, null);
});

test('selectionText copie au CARACTERE, pas a la ligne', () => {
  const t = new Transcript(80);
  t.write('alpha beta gamma\nseconde ligne ici\n');
  assert.deepEqual(t.selectionText({ fromRow: 0, fromCol: 6, toRow: 0, toCol: 9 }), { text: 'beta', rows: 1 });
  assert.deepEqual(t.selectionText({ fromRow: 0, fromCol: 11, toRow: 1, toCol: 6 }), {
    text: 'gamma\nseconde',
    rows: 2,
  });
  // Glisser vers la gauche (ancre a droite) : meme texte.
  assert.equal(t.selectionText({ fromRow: 0, fromCol: 9, toRow: 0, toCol: 6 }).text, 'beta');
  // Au-dela du texte de la ligne : on s'arrete au dernier caractere.
  assert.equal(t.selectionText({ fromRow: 0, fromCol: 11, toRow: 1, toCol: 999 }).text, 'gamma\nseconde ligne ici');
});

test('selectionText traverse une ligne wrappee (colonnes visibles)', () => {
  const t = new Transcript(20);
  t.write('une tres longue ligne qui wrappe sur plusieurs lignes\n');
  const v = t.view();
  assert.ok(v.lines.length > 2, 'la longue ligne est wrappee');
  const out = t.selectionText({ fromRow: 0, fromCol: 0, toRow: v.lines.length - 2, toCol: 999 }).text;
  const attendu = v.lines.slice(0, v.lines.length - 1).map(stripAnsi).join('\n');
  assert.equal(out, attendu);
});

test('buildFrame : la sélection est surlignée en vidéo inverse', () => {
  const t = new Transcript(80);
  for (let i = 0; i < 6; i += 1) t.write(`l${i}\n`);
  const v = t.view();
  const state = { ...initialState(), selection: { fromRow: 1, fromCol: 0, toRow: 2, toCol: 1 } };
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
