/**
 * COUCHE 5 (support) — L'environnement de la machine, mesure une fois.
 *
 * Le bug qui coute le plus de tours n'est pas dans le harness : le modele ecrit
 * `ls` sur Windows, l'outil renvoie « 'ls' n'est pas reconnu », et il improvise.
 * Ce n'est pas un probleme de modele, c'est un probleme d'information.
 *
 * Tentant, donc, d'ecrire « ici c'est cmd.exe, pas de POSIX ». Faux : Git for
 * Windows met `ls`, `find` et `wc` dans le PATH, donc ils marchent parfois. La
 * seule information honnete est celle qu'on mesure — on sonde donc les
 * commandes une fois, on met le resultat en cache dans le projet, et on dit au
 * modele ce qui existe reellement, sans jamais affirmer un faux negatif.
 */

import { execSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { arch, release, type as osType } from 'node:os';
import { dirname, join, win32 as win32Path } from 'node:path';

export type ShellFamily = 'cmd' | 'powershell' | 'posix';

/** Le systeme, pas le shell : Linux et macOS partagent `/bin/sh` mais pas les
 * outils (`sed -i` n'a pas la meme syntaxe), donc il faut les distinguer. */
export type OsKind = 'windows' | 'mac' | 'linux' | 'other';

/** Ce qui ne coute rien a obtenir : aucun processus lance. */
export type PlatformFingerprint = {
  os: string;
  osKind: OsKind;
  arch: string;
  /** Shell que `tools/bash.ts` utilise reellement. */
  shell: string;
  family: ShellFamily;
  node: string;
  cwd: string;
};

export type PlatformInfo = PlatformFingerprint & {
  /** Commandes trouvees dans le PATH ; `undefined` si la sonde n'a pas pu tourner. */
  available: string[] | undefined;
  detectedAt: string;
};

/** Outillage commun aux trois systemes (souvent present sur Windows via Git). */
const COMMON_PROBED = [
  'ls',
  'cat',
  'grep',
  'rm',
  'which',
  'find',
  'wc',
  'sed',
  'node',
  'npm',
  'git',
  'make',
  'python',
  'python3',
];

/**
 * On ne sonde que ce qui a un sens sur la machine : annoncer « brew absent »
 * sur Windows, c'est du bruit paye a chaque tour.
 */
export function probedFor(osKind: OsKind): string[] {
  if (osKind === 'windows') return [...COMMON_PROBED, 'winget', 'choco', 'scoop'];
  if (osKind === 'mac') return [...COMMON_PROBED, 'brew'];
  if (osKind === 'linux') return [...COMMON_PROBED, 'apt-get', 'dnf', 'pacman', 'apk'];
  return COMMON_PROBED;
}

/** Union : sert au parsing, qui ne doit rien jeter d'utile. */
const ALL_PROBED = [...new Set(['windows', 'mac', 'linux'].flatMap((k) => probedFor(k as OsKind)))];

/** Le gestionnaire de paquets a conseiller, selon ce que la sonde a trouve. */
const PACKAGE_MANAGERS: { command: string; hint: string }[] = [
  { command: 'brew', hint: 'brew install' },
  { command: 'winget', hint: 'winget install' },
  { command: 'choco', hint: 'choco install' },
  { command: 'scoop', hint: 'scoop install' },
  { command: 'apt-get', hint: 'apt-get install' },
  { command: 'dnf', hint: 'dnf install' },
  { command: 'pacman', hint: 'pacman -S' },
  { command: 'apk', hint: 'apk add' },
];

export function osKindOf(platform: string = process.platform): OsKind {
  if (platform === 'win32') return 'windows';
  if (platform === 'darwin') return 'mac';
  if (platform === 'linux') return 'linux';
  return 'other';
}

export function shellFamilyOf(shell: string): ShellFamily {
  const value = shell.toLowerCase();
  if (value.includes('powershell') || value.includes('pwsh')) return 'powershell';
  if (value.includes('cmd.exe') || value.endsWith('cmd')) return 'cmd';
  return 'posix';
}

export function fingerprint(
  cwd: string,
  env: NodeJS.ProcessEnv = process.env,
  platform: string = process.platform,
): PlatformFingerprint {
  const explicit = env.HARNESS_SHELL?.trim();
  const shell = explicit || (platform === 'win32' ? (env.ComSpec?.trim() || 'cmd.exe') : '/bin/sh');
  return {
    os: `${osType()} ${release()}`,
    osKind: osKindOf(platform),
    arch: arch(),
    shell,
    family: shellFamilyOf(shell),
    node: process.version,
    cwd,
  };
}

/**
 * Sonde les commandes du PATH. Une seule invocation, un timeout court, et
 * `undefined` en cas d'echec : mieux vaut ne rien dire que de mentir.
 */
export function probeAvailable(fp: PlatformFingerprint): string[] | undefined {
  const command =
    fp.family === 'posix'
      ? `for c in ${probedFor(fp.osKind).join(' ')}; do command -v "$c" >/dev/null 2>&1 && printf '%s ' "$c"; done`
      : /* cmd / powershell : where.exe accepte plusieurs motifs */ `where ${probedFor(fp.osKind).join(' ')}`;
  try {
    const out = execSync(command, {
      cwd: fp.cwd,
      shell: fp.shell,
      timeout: 5000,
      windowsHide: true,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    });
    return parseProbe(out, fp.family);
  } catch (err) {
    // `where` sort en code 1 des qu'un motif manque : la sortie reste bonne.
    const partial = (err as { stdout?: string }).stdout;
    return partial ? parseProbe(partial, fp.family) : undefined;
  }
}

export function parseProbe(output: string, family: ShellFamily): string[] {
  const found = new Set<string>();
  if (family === 'posix') {
    for (const token of output.split(/\s+/)) if (token) found.add(token);
  } else {
    // `where` renvoie des chemins complets, un par ligne — et ils contiennent
    // des espaces (« C:\Program Files\Git\usr\bin\ls.exe »), donc pas question
    // de decouper sur les espaces.
    for (const line of output.split(/\r?\n/)) {
      const file = line.trim();
      if (!file) continue;
      const name = win32Path.basename(file, win32Path.extname(file)).toLowerCase();
      if (ALL_PROBED.includes(name)) found.add(name);
    }
  }
  return ALL_PROBED.filter((c) => found.has(c));
}

export function platformCachePath(cwd: string): string {
  return join(cwd, '.harness', 'platform.json');
}

function sameFingerprint(a: PlatformFingerprint, b: PlatformFingerprint): boolean {
  return (
    a.os === b.os &&
    a.osKind === b.osKind &&
    a.arch === b.arch &&
    a.shell === b.shell &&
    a.node === b.node &&
    a.cwd === b.cwd
  );
}

/** Detecte avec sonde (utilise par `loadPlatform` quand le cache est perime). */
export function detectPlatform(
  cwd: string,
  env: NodeJS.ProcessEnv = process.env,
  platform: string = process.platform,
  probe: (fp: PlatformFingerprint) => string[] | undefined = probeAvailable,
): PlatformInfo {
  const fp = fingerprint(cwd, env, platform);
  return { ...fp, available: probe(fp), detectedAt: new Date().toISOString() };
}

/**
 * Le point d'entree normal : le cache du projet est reutilise tel quel si l'OS,
 * le shell, l'archi, Node et le repertoire n'ont pas bouge — donc pas de sonde
 * a chaque session. Poser `HARNESS_SHELL=bash` plus tard l'invalide, sinon on
 * continuerait a decrire un shell qui n'est plus utilise.
 */
export function loadPlatform(
  cwd: string,
  env: NodeJS.ProcessEnv = process.env,
  platform: string = process.platform,
  probe: (fp: PlatformFingerprint) => string[] | undefined = probeAvailable,
): PlatformInfo {
  const fp = fingerprint(cwd, env, platform);
  const cached = readCache(cwd);
  if (cached && sameFingerprint(cached, fp)) return cached;
  const info = { ...fp, available: probe(fp), detectedAt: new Date().toISOString() };
  writeCache(cwd, info);
  return info;
}

function readCache(cwd: string): PlatformInfo | undefined {
  const file = platformCachePath(cwd);
  if (!existsSync(file)) return undefined;
  try {
    return JSON.parse(readFileSync(file, 'utf8')) as PlatformInfo;
  } catch {
    return undefined;
  }
}

function writeCache(cwd: string, info: PlatformInfo): void {
  try {
    mkdirSync(dirname(platformCachePath(cwd)), { recursive: true });
    writeFileSync(platformCachePath(cwd), `${JSON.stringify(info, null, 2)}\n`);
  } catch {
    // Repertoire en lecture seule : l'info reste valable pour cette session.
  }
}

/**
 * Le bloc injecte dans le prompt systeme. Court : il est paye a chaque tour, et
 * il doit rester negligeable devant un budget de contexte de 3 200 tokens.
 */
// Accepte le sous-ensemble reellement lu : pas besoin du detectedAt du cache.
export function platformSection(info: PlatformFingerprint & { available: string[] | undefined }): string {
  const label = { windows: 'Windows', mac: 'macOS', linux: 'Linux', other: 'OS inconnu' }[info.osKind];
  const lines = ['## Environnement', `OS: ${info.os} (${info.arch}, ${label}). Shell des outils: ${info.shell}.`];

  const packages = PACKAGE_MANAGERS.find((p) => info.available?.includes(p.command));

  if (info.available) {
    const there = info.available.join(' ');
    const missing = probedFor(info.osKind).filter((c) => !info.available!.includes(c));
    lines.push(`Trouvees dans le PATH: ${there || '(aucune)'}.${missing.length > 0 ? ` Absentes: ${missing.join(' ')}.` : ''}`);
  }

  if (info.family === 'cmd') {
    lines.push('Builtins cmd.exe toujours disponibles: dir, type, findstr, del, where, copy, move, mkdir.');
    if (packages) lines.push(`Paquets: ${packages.hint} ...`);
  } else if (info.family === 'powershell') {
    lines.push('PowerShell: Get-ChildItem, Get-Content, Select-String, Remove-Item, Get-Command.');
  } else if (info.osKind === 'mac') {
    // Le piege macOS n'est pas l'absence de commandes, c'est BSD vs GNU.
    lines.push('Outils BSD (macOS), pas GNU: sed -i exige une extension (sed -i \'\' ...), grep -P absent, xargs sans -r, pas de --color=auto.');
    if (packages) lines.push(`Paquets: ${packages.hint} ...`);
  } else if (info.osKind === 'linux') {
    lines.push('Outils GNU: sed -i "s/a/b/" direct, grep -P disponible.');
    if (packages) lines.push(`Paquets: ${packages.hint} ... (root requis, sinon rien n'est installable).`);
  }

  if (info.available && !info.available.includes('python') && info.available.includes('python3')) {
    lines.push('python absent: utilise python3.');
  }

  lines.push(
    `Node ${info.node}. cwd: ${info.cwd}.`,
    "Si une commande est inconnue, prends-en une de la liste ci-dessus (ou son equivalent); ne rejoue pas la meme.",
  );
  return lines.join('\n');
}
