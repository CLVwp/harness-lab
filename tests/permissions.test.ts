import { test } from 'node:test';
import assert from 'node:assert/strict';
import { authorize, createPolicy, dangerReason, setMode } from '../src/harness/permissions.ts';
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
  const policy = createPolicy('auto');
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

test('accept autorise les ecritures de fichiers mais demande pour bash', async () => {
  const policy = createPolicy('accept');
  const write = await authorize({ policy, tool: 'write_file', args: { path: 'a', content: 'x' } });
  assert.equal(write.allowed, true, 'ecriture sans approbation en mode accept');

  const shell = await authorize({ policy, tool: 'bash', args: { command: 'mkdir test' }, approve: async () => false });
  assert.equal(shell.allowed, false, 'bash reste sur approbation en mode accept');
});

test('auto autorise tout mais escalade quand meme les commandes sensibles', async () => {
  const policy = createPolicy('auto');
  const ok = await authorize({ policy, tool: 'bash', args: { command: 'mkdir test' } });
  assert.equal(ok.allowed, true);

  let asked = false;
  const danger = await authorize({
    policy,
    tool: 'bash',
    args: { command: 'git push origin main' },
    approve: async () => {
      asked = true;
      return false;
    },
  });
  assert.equal(asked, true, 'git push doit passer par une approbation meme en auto');
  assert.equal(danger.allowed, false);
});

test('setMode change la politique a chaud, sur la meme reference', async () => {
  const policy = createPolicy('default');
  const before = await authorize({ policy, tool: 'write_file', args: { path: 'a', content: 'x' }, nonInteractive: true });
  assert.equal(before.allowed, false);

  setMode(policy, 'auto');
  assert.equal(policy.mode, 'auto');
  const after = await authorize({ policy, tool: 'write_file', args: { path: 'a', content: 'x' } });
  assert.equal(after.allowed, true);

  setMode(policy, 'read-only');
  const blocked = await authorize({ policy, tool: 'write_file', args: { path: 'a', content: 'x' } });
  assert.equal(blocked.allowed, false);
});
