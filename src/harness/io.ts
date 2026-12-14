/**
 * GARDE-FOU I/O — compte chaque octet ecrit sur disque par le harness.
 *
 * Pourquoi : un agent qui boucle peut réécrire le même fichier des dizaines
 * de fois par tour (edit -> relecture -> edit...), et un logger mal écrit
 * peut récrire un fichier entier chaque seconde. Sur un SSD, ça use le TBW
 * (le cas Antigravity : 210 To écrits, 20 % de vie perdus en quelques mois).
 *
 * Ce module ne bloque rien de lui-même : il mesure, détecte les "hot files"
 * (N réécritures en T secondes sur le même chemin) et expose un rate-limit
 * par fichier par tour que `tools/fs.ts` consulte avant d'écrire. Le rapport
 * est visible via `/io`.
 */

export type IoGuardOptions = {
  /** Seuil d'alerte sur le total de la session, en Mo (défaut 50). */
  warnMb?: number;
  /** Plafond d'octets par tour utilisateur, en Mo (défaut 20). */
  maxWriteMbPerTurn?: number;
  /** Nombre de writes sur un même fichier... */
  hotWrites?: number;
  /** ...dans cette fenêtre glissante, en ms (défaut 10 000) = hot file. */
  hotWindowMs?: number;
  /** Rate-limit dur : au-delà, `fs.ts` refuse l'écriture (défaut 20/tour). */
  maxWritesPerFilePerTurn?: number;
};

export type FileIo = {
  writes: number;
  bytes: number;
  /** Timestamps des writes récents, pour la fenêtre glissante du hot-file. */
  stamps: number[];
};

export type TurnReport = {
  writes: number;
  bytes: number;
  exceeded: boolean;
  overLimitFiles: string[];
};

function defaultOpts(o: IoGuardOptions = {}): Required<IoGuardOptions> {
  return {
    warnMb: o.warnMb ?? 50,
    maxWriteMbPerTurn: o.maxWriteMbPerTurn ?? 20,
    hotWrites: o.hotWrites ?? 8,
    hotWindowMs: o.hotWindowMs ?? 10_000,
    maxWritesPerFilePerTurn: o.maxWritesPerFilePerTurn ?? 20,
  };
}

export class IoGuard {
  readonly opts: Required<IoGuardOptions>;
  totalWrites = 0;
  totalBytes = 0;
  /** Écritures sautées parce que le contenu était identique. */
  noops = 0;
  private files = new Map<string, FileIo>();
  private turnWrites = 0;
  private turnBytes = 0;
  private turnFileWrites = new Map<string, number>();

  constructor(options: IoGuardOptions = {}) {
    this.opts = defaultOpts(options);
  }

  /** Appelé au début de chaque tour utilisateur (`agent.send`). */
  startTurn(): void {
    this.turnWrites = 0;
    this.turnBytes = 0;
    this.turnFileWrites.clear();
  }

  /**
   * Enregistre une écriture. Retourne `hot` si le fichier vient de franchir
   * le seuil de la fenêtre glissante, et `overLimit` si le rate-limit par
   * fichier/tour est dépassé (l'appelant doit alors refuser l'écriture).
   */
  recordWrite(path: string, bytes: number, now = Date.now()): { hot: boolean; overLimit: boolean } {
    this.totalWrites += 1;
    this.totalBytes += bytes;
    this.turnWrites += 1;
    this.turnBytes += bytes;

    let file = this.files.get(path);
    if (!file) {
      file = { writes: 0, bytes: 0, stamps: [] };
      this.files.set(path, file);
    }
    file.writes += 1;
    file.bytes += bytes;
    file.stamps.push(now);
    const cutoff = now - this.opts.hotWindowMs;
    while (file.stamps.length > 0 && file.stamps[0] < cutoff) file.stamps.shift();
    const hot = file.stamps.length >= this.opts.hotWrites;

    const perFile = (this.turnFileWrites.get(path) ?? 0) + 1;
    this.turnFileWrites.set(path, perFile);
    return { hot, overLimit: perFile > this.opts.maxWritesPerFilePerTurn };
  }

  /** Appelé quand une écriture est sautée (contenu identique). */
  recordNoop(path: string): void {
    this.noops += 1;
    let file = this.files.get(path);
    if (!file) {
      file = { writes: 0, bytes: 0, stamps: [] };
      this.files.set(path, file);
    }
  }

  /** Vérifié par `fs.ts` AVANT d'écrire : true = refuser cette écriture. */
  rateLimited(path: string): boolean {
    return (this.turnFileWrites.get(path) ?? 0) >= this.opts.maxWritesPerFilePerTurn;
  }

  /** Bilan du tour courant, appelé par l'agent en fin de `send`. */
  endTurn(): TurnReport {
    const overLimitFiles = [...this.turnFileWrites.entries()]
      .filter(([, n]) => n > this.opts.maxWritesPerFilePerTurn)
      .map(([p]) => p);
    return {
      writes: this.turnWrites,
      bytes: this.turnBytes,
      exceeded: this.turnBytes > this.opts.maxWriteMbPerTurn * 1024 * 1024,
      overLimitFiles,
    };
  }

  hotFiles(now = Date.now()): { path: string; writes: number; bytes: number }[] {
    const cutoff = now - this.opts.hotWindowMs;
    return [...this.files.entries()]
      .map(([path, f]) => ({ path, writes: f.stamps.filter((s) => s >= cutoff).length, bytes: f.bytes }))
      .filter((f) => f.writes >= this.opts.hotWrites)
      .sort((a, b) => b.writes - a.writes);
  }

  /** true si le total de la session dépasse le seuil d'alerte. */
  overWarnThreshold(): boolean {
    return this.totalBytes > this.opts.warnMb * 1024 * 1024;
  }

  private static fmtMo(bytes: number): string {
    if (bytes >= 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} Mo`;
    if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} Ko`;
    return `${bytes} o`;
  }

  /** Rapport texte pour la commande `/io`. */
  summary(): string {
    const lines: string[] = [
      `I/O session : ${this.totalWrites} écriture(s), ${IoGuard.fmtMo(this.totalBytes)}` +
        (this.overWarnThreshold() ? `  ⚠ dépasse le seuil d'alerte (${this.opts.warnMb} Mo)` : ''),
      `ce tour    : ${this.turnWrites} écriture(s), ${IoGuard.fmtMo(this.turnBytes)} (plafond ${this.opts.maxWriteMbPerTurn} Mo/tour)`,
      `no-ops     : ${this.noops} écriture(s) évitée(s) (contenu identique)`,
    ];
    const hot = this.hotFiles();
    if (hot.length > 0) {
      lines.push(`hot files  : ${hot.length} fichier(s) réécrit(s) ≥${this.opts.hotWrites} fois en ${this.opts.hotWindowMs / 1000}s`);
      for (const f of hot.slice(0, 5)) {
        lines.push(`  ${f.path}  (${f.writes} writes récents, ${IoGuard.fmtMo(f.bytes)} au total)`);
      }
    }
    const top = [...this.files.entries()].sort((a, b) => b[1].bytes - a[1].bytes).slice(0, 5);
    if (top.length > 0) {
      lines.push('top fichiers:');
      for (const [path, f] of top) {
        lines.push(`  ${path}  (${f.writes} writes, ${IoGuard.fmtMo(f.bytes)})`);
      }
    }
    return lines.join('\n');
  }
}

export function createIoGuard(options: IoGuardOptions = {}): IoGuard {
  return new IoGuard(options);
}
