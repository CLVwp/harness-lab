import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createAgent } from '../src/harness/agent.ts';
import { createMockProvider } from '../src/core/providers/mock.ts';
import { createPolicy } from '../src/harness/permissions.ts';
import { createDefaultTools } from '../src/harness/tools/index.ts';
import { createApprovalBridge } from '../src/cli/repl.ts';
import { parseKeys } from '../src/cli/screen.ts';
import { startTui } from '../src/cli/tui.ts';

type Fake = {
  keys(chunk: string): void;
  lastLines(): string[];
  text(): string;
  closed: boolean;
  resized(): void;
};

/** Ecran factice : capture les cadres au lieu de peindre un terminal. */
function fakeScreen(rows = 18, cols = 70): { screen: Record<string, unknown>; fake: Fake } {
  let onKeys: (keys: ReturnType<typeof parseKeys>) => void = () => {};
  let onResize: () => void = () => {};
  const draws: string[][] = [];
  const state = { closed: false, rows, cols };

  const screen = {
    get cols() {
      return state.cols;
    },
    get rows() {
      return state.rows;
    },
    draw(lines: string[]) {
      draws.push(lines);
    },
    onKeys(handler: (keys: ReturnType<typeof parseKeys>) => void) {
      onKeys = handler;
    },
    onResize(handler: () => void) {
      onResize = handler;
    },
    close() {
      state.closed = true;
    },
  };

  const fake: Fake = {
    keys: (chunk) => onKeys(parseKeys(chunk)),
    lastLines: () => draws.at(-1) ?? [],
    text: () => (draws.at(-1) ?? []).join('\n'),
    get closed() {
      return state.closed;
    },
    resized: () => {
      state.cols = 40;
      onResize();
    },
  };
  return { screen, fake };
}

const tick = (ms = 40) => new Promise((resolve) => setTimeout(resolve, ms));

async function setup() {
  const cwd = await mkdtemp(join(tmpdir(), 'harness-tui-'));
  const tools = createDefaultTools();
  const approvalBridge = createApprovalBridge();
  const agent = createAgent({
    provider: createMockProvider([
      { kind: 'tools', calls: [{ name: 'write_file', args: { path: 'x.txt', content: 'hi' } }] },
      { kind: 'text', text: 'fichier ecrit' },
    ]),
    model: 'mock-1',
    tools,
    systemPrompt: 'SYSTEME',
    cwd,
    approve: approvalBridge.approve,
  });
  const { screen, fake } = fakeScreen();
  const done = startTui({
    agent,
    screen: screen as never,
    approvalBridge,
    banner: 'BANNIERE\n',
    commandCtx: {
      tools,
      sessionRef: { current: undefined },
      resumeSession: async (id) => `resume factice: ${id}`,
      provider: 'mock',
      model: 'mock-1',
      contextBudget: 3000,
      cwd,
      sessionDir: cwd,
      policy: createPolicy('default'),
    },
  });
  await tick();
  return { cwd, fake, done };
}

test('la TUI peint le transcript, la saisie et la barre d etat', async () => {
  const { fake, done } = await setup();
  const text = fake.text();
  assert.match(text, /BANNIERE/, 'la banniere arrive dans le transcript');
  assert.match(text, /mock\/mock-1/, "le modele et le provider sont visibles");
  assert.match(text, /contexte ~\d+\/3000/, 'la taille du contexte est visible');
  assert.match(text, /default/, 'le mode de permissions est visible');

  fake.keys('/exit\r');
  await done;
});

test('taper / ouvre la palette des commandes dans le cadre', async () => {
  const { fake, done } = await setup();
  fake.keys('/');
  await tick();
  const text = fake.text();
  assert.match(text, /\/context/, 'les commandes sont proposees');
  assert.match(text, /etat du contexte/, 'avec leur description');

  fake.keys('\u001B'); // Echap referme la palette
  await tick();
  assert.ok(!/etat du contexte/.test(fake.text()), 'Echap referme la palette');

  fake.keys('/exit\r');
  await done;
});

test('une approbation demandee par l agent se repond dans la ligne de saisie', async () => {
  const { cwd, fake, done } = await setup();
  fake.keys('ecris x.txt\r');
  await tick(80);
  assert.match(fake.text(), /autoriser write_file \? \(o\/N\)/, 'la question remplace le prompt');

  fake.keys('o\r');
  await tick(120);
  assert.equal(await readFile(join(cwd, 'x.txt'), 'utf8'), 'hi', 'la reponse o a bien autorise');
  assert.match(fake.text(), /fichier ecrit/, 'la conclusion de l agent est dans le transcript');

  fake.keys('/exit\r');
  await done;
  assert.equal(fake.closed, true, "l'ecran est rendu proprement a la sortie");
});

test('un redimensionnement recoupe le transcript et ne casse pas le cadre', async () => {
  const { fake, done } = await setup();
  fake.keys('/'); // ouvre la palette pour avoir un cadre charge
  await tick();
  fake.resized();
  await tick();
  assert.equal(fake.lastLines().length, 18, 'toujours exactement la hauteur de l ecran');

  fake.keys('\u0015'); // Ctrl+U vide la ligne
  fake.keys('/exit\r');
  await done;
});
