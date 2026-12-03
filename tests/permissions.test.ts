import { test } from 'node:test';
import assert from 'node:assert/strict';
import { authorize, createPolicy, dangerReason } from '../src/harness/permissions.ts';
import { resolveInside } from '../src/harness/tools/types.ts';
import { join } from 'node:path';

test('les outils lecture seule passent sans approbation', async () => {
  const result = await authorize({ policy: createPolicy('default'), tool: 'read_file', args: { path: 'a' } });
  assert.equal(result.allowed, true);
});

test('un outil en ecriture demande approbation : oui -> autorise, non -> refuse', async () => {
  const policy = createPolicy('default');
  const granted = await authorize({
    policy,
    tool: 'write_file',
    args: { path: 'a', content: 'x' },
    approve: async () => true,
  });
  assert.equal(granted.allowed, true);

  const denied = await authorize({
    policy,
    tool: 'write_file',
    args: { path: 'a', content: 'x' },
    approve: async () => false,
  });
  assert.equal(denied.allowed, false);
  assert.match(denied.reason ?? '', /refuse par l'utilisateur/);
});

test('en non interactif, ask devient deny', async () => {
  const result = await authorize({
    policy: createPolicy('default'),
    tool: 'bash',
    args: { command: 'ls' },
    nonInteractive: true,
  });
  assert.equal(result.allowed, false);
});

test('read-only interdit toute ecriture meme avec approbation', async () => {
  const result = await authorize({
    policy: createPolicy('read-only'),
    tool: 'write_file',
    args: { path: 'a', content: 'x' },
    approve: async () => true,
  });
  assert.equal(result.allowed, false);
});

test('une commande dangereuse escalade allow -> ask', async () => {
  assert.equal(dangerReason('bash', { command: 'git push origin main' }), 'git push (ecrit sur un depot distant)');
  const policy = { default: 'allow' as const, tools: {} };
  const result = await authorize({ policy, tool: 'bash', args: { command: 'git push' }, approve: async () => false });
  assert.equal(result.allowed, false);
  assert.match(result.reason ?? '', /git push/);
});

test('dangerReason ignore les outils non shell', () => {
  assert.equal(dangerReason('write_file', { path: 'x', content: 'git push' }), undefined);
});

test('resolveInside refuse de sortir du repertoire de travail', () => {
  const cwd = process.cwd();
  assert.equal(resolveInside(cwd, 'src/main.ts'), join(cwd, 'src/main.ts'));
  assert.throws(() => resolveInside(cwd, '../secret.txt'), /sort du repertoire/);
  assert.throws(() => resolveInside(cwd, '/etc/passwd'), /sort du repertoire/);
  assert.throws(() => resolveInside(cwd, ''), /chaine non vide/);
});

test('resolveInside autorise la racine elle-meme', () => {
  const cwd = process.cwd();
  assert.equal(resolveInside(cwd, '.'), cwd);
});
