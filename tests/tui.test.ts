import { test } from 'node:test';
import assert from 'node:assert/strict';
import { padVisible, truncateVisible, visibleLength, wrapAnsi } from '../src/cli/ansi.ts';
import { parseKeys } from '../src/cli/screen.ts';
import {
  buildFrame,
  initialState,
  paletteItems,
  paletteLayout,
  reduce,
  type CommandInfo,
  type ReduceOpts,
  type TuiState,
} from '../src/cli/tui-model.ts';
import { Transcript } from '../src/cli/tui.ts';
import { COMMANDS } from '../src/cli/commands.ts';

const COMMANDS_INFO: CommandInfo[] = Object.entries(COMMANDS).map(([name, handler]) => ({
  name,
  description: handler.description,
}));

function opts(state: TuiState, rows = 20): ReduceOpts {
  const items = paletteItems(state.input, COMMANDS_INFO);
  const layout = items ? paletteLayout(rows, items.length) : { top: rows - 1, count: 0 };
  return { commands: COMMANDS_INFO, page: 5, paletteTop: layout.top, paletteCount: layout.count };
}

/** Joue une suite de touches et renvoie l'etat + les actions declenchees. */
function play(state: TuiState, keys: string[], rows = 20): { state: TuiState; submits: string[]; last: string } {
  const submits: string[] = [];
  let last = '';
  for (const chunk of keys) {
    for (const key of parseKeys(chunk)) {
      const result = reduce(state, key, opts(state, rows));
      state = result.state;
      if (result.action?.kind) last = result.action.kind;
      if (result.action?.kind === 'submit') submits.push(result.action.text);
    }
  }
  return { state, submits, last };
}

test('visibleLength ignore les couleurs, truncateVisible les referme', () => {
  const red = '\u001B[31mabc\u001B[0m';
  assert.equal(visibleLength(red), 3);
  assert.equal(truncateVisible(red, 2), '\u001B[31mab\u001B[0m');
  assert.equal(padVisible('ab', 5), 'ab   ');
});

test('wrapAnsi coupe aux mots et rouvre la couleur sur la ligne suivante', () => {
  const lines = wrapAnsi('\u001B[2malpha beta gamma\u001B[0m', 11);
  assert.equal(lines.length, 2);
  assert.equal(visibleLength(lines[0]), 10);
  assert.ok(lines[1].endsWith('[0m'), 'la couleur se referme');
  assert.ok(lines[1].startsWith('\u001B[2m'), 'la couleur doit continuer');
  assert.equal(visibleLength(lines[1]), 5);
});

test('wrapAnsi coupe au dur un mot plus long que la largeur', () => {
  const lines = wrapAnsi('abcdefghij', 4);
  assert.deepEqual(lines.map(visibleLength), [4, 4, 2]);
});

test('parseKeys traduit fleches, souris, molette et controles', () => {
  assert.deepEqual(parseKeys('\u001B[A'), [{ name: 'up' }]);
  assert.deepEqual(parseKeys('\u001B[<0;5;3M'), [{ name: 'click', x: 5, y: 3 }]);
  assert.deepEqual(parseKeys('\u001B[<64;1;1M'), [{ name: 'wheel', direction: 'up' }]);
  assert.deepEqual(parseKeys('\u0003'), [{ name: 'ctrl-c' }]);
  assert.deepEqual(parseKeys('\u007F'), [{ name: 'backspace' }]);
  assert.deepEqual(parseKeys('ab'), [{ name: 'char', text: 'ab' }]);
  assert.deepEqual(parseKeys('\u001B[200~ab\ncd\u001B[201~'), [{ name: 'char', text: 'ab\ncd' }]);
});

test('la palette ne s ouvre que sur le nom de commande, pas sur ses arguments', () => {
  // L'ordre suit celui de COMMANDS : /context est declare avant /compact.
  assert.deepEqual(paletteItems('/co', COMMANDS_INFO)?.map((c) => c.name), ['/context', '/compact']);
  assert.equal(paletteItems('/mode au', COMMANDS_INFO), null);
  assert.equal(paletteItems('bonjour', COMMANDS_INFO), null);
  assert.equal(paletteItems('/zzz', COMMANDS_INFO), null);
});

test('taper / co puis Tab complete, les fleches choisissent, Entree execute', () => {
  const { state, submits } = play(initialState(), ['/', 'c', 'o']);
  assert.equal(state.input, '/co');

  const completed = play(state, ['\t']).state;
  assert.equal(completed.input, '/context');

  const moved = play(state, ['\u001B[B']);
  assert.equal(moved.state.selected, 1);
  assert.deepEqual(moved.submits, [], 'les fleches seules ne declenchent rien');

  const chosen = play(state, ['\u001B[B', '\r']);
  assert.deepEqual(chosen.submits, ['/compact'], 'Entree execute la ligne selectionnee');
});

test('un clic dans la palette selectionne et execute la commande cliquee', () => {
  const rows = 20;
  const state = { ...initialState(), input: '/' };
  const items = paletteItems(state.input, COMMANDS_INFO)!;
  const layout = paletteLayout(rows, items.length);
  const target = 2;

  const result = reduce(
    state,
    { name: 'click', x: 3, y: layout.top + target },
    { commands: COMMANDS_INFO, page: 5, paletteTop: layout.top, paletteCount: layout.count },
  );
  assert.deepEqual(result.action, { kind: 'submit', text: items[target].name });
});

test('hors palette, les fleches remontent l historique', () => {
  const state: TuiState = { ...initialState(), history: ['premier', 'second'], historyIndex: -1 };
  const up = play(state, ['\u001B[A']).state;
  assert.equal(up.input, 'second');
  const twice = play(up, ['\u001B[A']).state;
  assert.equal(twice.input, 'premier');
  assert.equal(play(twice, ['\u001B[B']).state.input, 'second');
});

test('Ctrl+C, Ctrl+L et Echap renvoient les bonnes actions', () => {
  assert.equal(play({ ...initialState(), input: 'abc' }, ['\u0003']).last, 'abort');
  assert.equal(play(initialState(), ['\u000C']).last, 'clear');
  assert.equal(play({ ...initialState(), input: 'abc' }, ['\u001B']).state.input, '');
});

test('buildFrame remplit exactement l ecran : transcript, palette, saisie, etat', () => {
  const transcript = Array.from({ length: 40 }, (_, i) => `ligne ${i}`);
  const state: TuiState = { ...initialState(), input: '/' };
  const frame = buildFrame({
    transcript,
    state,
    status: ['ETAT'],
    items: paletteItems('/', COMMANDS_INFO),
    cols: 60,
    rows: 12,
  });

  assert.equal(frame.lines.length, 12);
  assert.match(frame.lines[11], /ETAT/, "l'etat est la derniere ligne");
  assert.ok(frame.lines[10].includes('/'), 'la saisie est juste au-dessus');
  // Le transcript est ancre en bas : on voit les dernieres lignes.
  const visible = frame.lines.slice(0, frame.paletteTop - 1).join('\n');
  assert.ok(visible.includes('ligne 39'), 'la derniere ligne du transcript est visible');
  assert.ok(!visible.includes('ligne 0 '), 'les vieilles lignes sont hors ecran');
  assert.equal(frame.cursor?.row, 11);
});

test('le defilement remonte dans le transcript sans depasser le debut', () => {
  const transcript = Array.from({ length: 10 }, (_, i) => `l${i}`);
  const frame = buildFrame({
    transcript,
    state: { ...initialState(), scroll: 4 },
    status: [],
    items: null,
    cols: 40,
    rows: 8,
  });
  // 6 lignes visibles (rows - 2), 10 lignes, scroll 4 -> l0..l5
  assert.ok(frame.lines[0].includes('l0'));
  assert.ok(frame.lines[5].includes('l5'));

  const over = buildFrame({
    transcript,
    state: { ...initialState(), scroll: 999 },
    status: [],
    items: null,
    cols: 40,
    rows: 8,
  });
  assert.ok(over.lines[0].includes('l0'), 'un scroll extreme ne casse rien');
});

test('Transcript recolle les morceaux de tokens et se recoupe au redimensionnement', () => {
  const transcript = new Transcript(40);
  transcript.write('bon');
  transcript.write('jour le monde');
  assert.deepEqual(transcript.lines(), ['bonjour le monde']);

  transcript.write('\nseconde ligne');
  assert.deepEqual(transcript.lines(), ['bonjour le monde', 'seconde ligne']);

  transcript.setWidth(200);
  transcript.write(' et suite');
  assert.deepEqual(transcript.lines(), ['bonjour le monde', 'seconde ligne et suite']);

  transcript.setWidth(10);
  assert.equal(transcript.lines()[0], 'bonjour le');
});

test('Transcript redecoupe progressivement une ligne qui grandit', () => {
  const transcript = new Transcript(10);
  transcript.write('aaaa bbbb');
  transcript.write(' cccc');
  assert.deepEqual(transcript.lines(), ['aaaa bbbb', 'cccc']);
});
