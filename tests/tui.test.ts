import { test } from 'node:test';
import assert from 'node:assert/strict';
import { padVisible, truncateVisible, visibleLength, wrapAnsi } from '../src/cli/ansi.ts';
import { createKeyParser, openScreen, osc52Supported, parseKeys } from '../src/cli/screen.ts';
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
  // Un collage multiligne est aplati : la ligne de saisie est une seule ligne.
  assert.deepEqual(parseKeys('\u001B[200~ab\ncd\u001B[201~'), [{ name: 'char', text: 'ab cd' }]);
});

test('la palette ne s ouvre que sur le nom de commande, pas sur ses arguments', () => {
  // L'ordre suit celui de COMMANDS : /context est declare avant /compact.
  assert.deepEqual(paletteItems('/co', COMMANDS_INFO)?.map((c) => c.name), ['/context', '/compact']);
  assert.equal(paletteItems('/mode au', COMMANDS_INFO), null);
  assert.equal(paletteItems('bonjour', COMMANDS_INFO), null);
  assert.equal(paletteItems('/zzz', COMMANDS_INFO), null);
});

test('taper / co puis Tab complete, les fleches choisissent, Entree execute', () => {
  const { state } = play(initialState(), ['/', 'c', 'o']);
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

test('PageUp remonte dans le passe, PageDown revient vers le present', () => {
  const base: TuiState = { ...initialState(), scroll: 10 };
  assert.equal(reduce(base, { name: 'pgup' }, opts(base)).state.scroll, 15, 'PageUp = vers le vieux transcript');
  assert.equal(reduce(base, { name: 'pgdn' }, opts(base)).state.scroll, 5, 'PageDown = vers le present');
  assert.equal(
    reduce({ ...base, scroll: 2 }, { name: 'pgdn' }, opts(base)).state.scroll,
    0,
    'PageDown ne passe pas sous zero',
  );
});

test('la fenetre de palette suit la selection : on ne choisit jamais une ligne invisible', () => {
  const rows = 20;
  let state: TuiState = { ...initialState(), input: '/' };
  const items = paletteItems('/', COMMANDS_INFO)!;
  const layout = paletteLayout(rows, items.length);
  assert.ok(items.length > layout.count, 'le test ne vaut que si la liste deborde la fenetre');

  for (let i = 0; i < layout.count + 3; i += 1) state = reduce(state, { name: 'down' }, opts(state, rows)).state;
  assert.equal(state.selected, layout.count + 3);

  const frame = buildFrame({ transcript: [], state, status: ['m'], items, cols: 60, rows });
  const paletteLines = frame.lines.slice(layout.top - 1, layout.top - 1 + layout.count);
  assert.equal(paletteLines.filter((l) => l.includes('\u203A')).length, 1, 'la selection est visible');
  assert.equal(frame.paletteFirst, state.selected - layout.count + 1, 'la fenetre a defile juste ce qu il faut');

  // Le clic sur une row de palette doit viser l'element AFFICHE a cette row.
  const clicked = reduce(
    state,
    { name: 'click', x: 2, y: layout.top },
    { ...opts(state, rows), paletteFirst: frame.paletteFirst },
  );
  assert.deepEqual(clicked.action, { kind: 'submit', text: items[frame.paletteFirst].name });
});

test('un simple clic ne touche pas au presse-papiers, un glisser oui', () => {
  const state: TuiState = { ...initialState(), selection: { fromRow: 4, fromCol: 2, toRow: 4, toCol: 2 } };
  assert.equal(reduce(state, { name: 'mouseup', x: 3, y: 9 }, opts(state)).action, null);
  const dragged: TuiState = { ...state, selection: { fromRow: 4, fromCol: 2, toRow: 4, toCol: 9 } };
  assert.equal(reduce(dragged, { name: 'mouseup', x: 10, y: 9 }, opts(dragged)).action?.kind, 'copy');
});

test('un clic hors du transcript ne demarre pas de selection', () => {
  const transcript = Array.from({ length: 4 }, (_, i) => `l${i}`);
  const state = initialState();
  const frame = buildFrame({ transcript, state, status: ['ETAT'], items: null, cols: 40, rows: 8 });
  assert.equal(frame.rowMap.length, 4, 'rowMap ne couvre que les lignes reellement peintes');
  const onBlank = reduce(state, { name: 'click', x: 2, y: 5 }, { ...opts(state, 8), rowMap: frame.rowMap });
  assert.equal(onBlank.state.selection, null, 'une ligne vide sous le transcript ne selectionne rien');
  const onInput = reduce(state, { name: 'click', x: 2, y: 7 }, { ...opts(state, 8), rowMap: frame.rowMap });
  assert.equal(onInput.state.selection, null, 'la ligne de saisie ne selectionne rien');
  const onStatus = reduce(state, { name: 'click', x: 2, y: 8 }, { ...opts(state, 8), rowMap: frame.rowMap });
  assert.equal(onStatus.state.selection, null, 'la barre d etat ne selectionne rien');
});

test('le dessin est differentiel : seule la ligne qui change est repeinte', () => {
  const writes: string[] = [];
  const stdout = {
    columns: 40,
    rows: 6,
    write: (chunk: string) => (writes.push(String(chunk)), true),
    on() {},
    removeAllListeners() {},
  };
  const stdin = {
    isRaw: false,
    setRawMode() {},
    resume() {},
    pause() {},
    on() {},
    setEncoding() {},
    removeAllListeners() {},
  };
  const screen = openScreen({ stdin: stdin as never, stdout: stdout as never });
  const adressees = (s: string) => (s.match(/\u001B\[\d+;1H/g) ?? []).length;

  writes.length = 0;
  screen.draw(['a', 'b', 'c', 'd', 'e', 'f'], { row: 6, col: 3 });
  assert.equal(adressees(writes.join('')), 6, 'le premier cadre est peint en entier');

  writes.length = 0;
  screen.draw(['a', 'b', 'c', 'd', 'e', 'F'], { row: 6, col: 3 });
  assert.equal(adressees(writes.join('')), 1, 'une seule ligne a bouge : pas de clignotement');

  writes.length = 0;
  screen.draw(['a', 'b', 'c', 'd', 'e', 'F'], { row: 6, col: 2 });
  assert.equal(adressees(writes.join('')), 0, 'rien n a change : aucune ligne repeinte');
  screen.close();
});

test('les evenements souris ne fuient plus dans la ligne de saisie', () => {
  const E = String.fromCharCode(27);
  // SGR, le cas normal.
  assert.deepEqual(parseKeys(`${E}[<0;5;3M`), [{ name: 'click', x: 5, y: 3 }]);
  // X10 : les terminaux sans ?1006h (conhost, cmd) envoient ESC[M + 3 octets.
  // Avant, ces 3 octets partaient en clair dans la saisie.
  const x10 = `${E}[M` + String.fromCharCode(32, 37, 35);
  assert.deepEqual(parseKeys(x10), [{ name: 'click', x: 5, y: 3 }]);

  // Sequence coupee entre deux data : rien ne doit sortir tant qu'elle est incomplete.
  const parser = createKeyParser();
  assert.deepEqual(parser.feed(`${E}[<0;5`), [], 'aucune touche tant que la sequence est incomplete');
  assert.equal(parser.pending(), true);
  assert.deepEqual(parser.feed(';3M'), [{ name: 'click', x: 5, y: 3 }]);
  assert.equal(parser.pending(), false);

  // Echap seul : garde un court instant (il peut etre le debut d'une sequence),
  // puis tranche par le timer.
  assert.deepEqual(parser.feed(E), []);
  assert.deepEqual(parser.flush(), [{ name: 'escape' }]);

  // Sequence tronquee au flush : jetee, jamais tapee.
  parser.feed(`${E}[<32;5`);
  assert.deepEqual(parser.flush(), []);
  parser.feed(`${E}[M` + String.fromCharCode(32));
  assert.deepEqual(parser.flush(), []);

  // Echap suivi de frappe : la touche passe, le texte aussi.
  assert.deepEqual(parseKeys(`${E}abc`), [{ name: 'escape' }, { name: 'char', text: 'abc' }]);
});

test('OSC 52 seulement la ou le terminal le comprend', () => {
  const env = (o: Record<string, string>) => o as NodeJS.ProcessEnv;
  assert.equal(osc52Supported(env({ WT_SESSION: 'x' }), 'win32'), true, 'Windows Terminal');
  assert.equal(osc52Supported(env({}), 'win32'), false, 'conhost afficherait la sequence en clair');
  assert.equal(osc52Supported(env({ TERM_PROGRAM: 'vscode' }), 'win32'), true);
  assert.equal(osc52Supported(env({}), 'darwin'), true, 'seule voie disponible');
});

test('une fin de sequence souris livree en retard ne s ecrit pas dans la saisie', () => {
  const E = String.fromCharCode(27);
  const parser = createKeyParser();
  // Le debut arrive, la fin n'arrive pas : le timer abandonne la sequence.
  assert.deepEqual(parser.feed(`${E}[<0;41`), []);
  assert.deepEqual(parser.flush(), [], 'tronquee : rien de tape');
  // La fin arrive bien plus tard : avalee, jamais tapee dans la saisie.
  assert.deepEqual(parser.feed(';12m'), []);
  // La frappe normale reprend juste apres.
  assert.deepEqual(parser.feed('bonjour'), [{ name: 'char', text: 'bonjour' }]);
  // Et un evenement souris complet marche toujours.
  assert.deepEqual(parser.feed(`${E}[<0;5;3m`), [{ name: 'mouseup', x: 5, y: 3 }]);
});
