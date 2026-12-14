/**
 * COUCHE 8 — Sessions persistees (JSONL append-only).
 *
 * Append-only parce que c'est le seul format qui survit a un crash au milieu
 * d'un tour : on relit ce qui a ete ecrit, et on ignore la derniere ligne
 * eventuellement incomplete. Une session = un fichier, un evenement = une ligne.
 *
 * La compaction est le seul cas qui reecrit le fichier (via un fichier temporaire
 * puis rename) : c'est atomique, donc pas de session a moitie ecrasee.
 */

import { appendFile, mkdir, readdir, readFile, rename, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import type { Message, Usage } from '../core/types.ts';

export type SessionMeta = {
  id: string;
  createdAt: string;
  cwd: string;
  provider: string;
  model: string;
};

/**
 * Une commande bash exécutée par l'agent. Loggée dans la session (donc
 * reprise avec --resume) : visibilité sur ce qui a réellement tourné,
 * combien de temps, et combien de sortie — sans réécrire de fichier de log
 * à côté (le buffer de session suffit, voir `flush`).
 */
export type SessionInfo = SessionMeta & {
  bytes: number;
  messages: number;
  firstUser: string | null;
};

export type BashRecord = {
  at: string;
  cmd: string;
  code: number | null;
  ms: number;
  outBytes: number;
  timedOut: boolean;
};

type Record0 =
  | ({ t: 'meta' } & SessionMeta)
  | { t: 'message'; m: Message }
  | { t: 'usage'; input: number; output: number }
  | { t: 'note'; text: string }
  | { t: 'bash'; b: BashRecord };

export class SessionStore {
  readonly id: string;
  readonly meta: SessionMeta;
  readonly file: string;
  readonly messages: Message[] = [];
  usage: Usage = { inputTokens: 0, outputTokens: 0 };
  notes: string[] = [];
  bashLog: BashRecord[] = [];

  private constructor(meta: SessionMeta, file: string) {
    this.meta = meta;
    this.id = meta.id;
    this.file = file;
  }

  static async create(dir: string, meta: Omit<SessionMeta, 'id' | 'createdAt'> & { id?: string }): Promise<SessionStore> {
    await mkdir(dir, { recursive: true });
    const id = meta.id ?? newSessionId();
    const full: SessionMeta = { ...meta, id, createdAt: new Date().toISOString() };
    const store = new SessionStore(full, join(dir, `${id}.jsonl`));
    await appendFile(store.file, `${JSON.stringify({ t: 'meta', ...full })}\n`, 'utf8');
    return store;
  }

  static async open(dir: string, id: string): Promise<SessionStore> {
    const file = join(dir, `${id}.jsonl`);
    const text = await readFile(file, 'utf8');
    const lines = text.split('\n').filter((l) => l.trim());
    let meta: SessionMeta | undefined;
    const store = new SessionStore(
      { id, createdAt: new Date().toISOString(), cwd: process.cwd(), provider: '?', model: '?' },
      file,
    );

    for (const line of lines) {
      let record: Record0;
      try {
        record = JSON.parse(line) as Record0;
      } catch {
        continue; // ligne partielle (crash) : on saute
      }
      if (record.t === 'meta') {
        meta = {
          id: record.id,
          createdAt: record.createdAt,
          cwd: record.cwd,
          provider: record.provider,
          model: record.model,
        };
      } else if (record.t === 'message') {
        store.messages.push(record.m);
      } else if (record.t === 'usage') {
        store.usage = {
          inputTokens: store.usage.inputTokens + record.input,
          outputTokens: store.usage.outputTokens + record.output,
        };
      } else if (record.t === 'note') {
        store.notes.push(record.text);
      } else if (record.t === 'bash') {
        store.bashLog.push(record.b);
      }
    }

    if (meta) Object.assign(store.meta, meta);
    return store;
  }

  static async list(dir: string): Promise<SessionMeta[]> {
    return (await SessionStore.inspect(dir)).map(({ id, createdAt, cwd, provider, model }) => ({
      id,
      createdAt,
      cwd,
      provider,
      model,
    }));
  }

  /**
   * Résumé de chaque session pour le menu /sessions : métadonnées + taille du
   * fichier + nombre de messages + aperçu du premier prompt utilisateur (pour
   * reconnaître une session sans l'ouvrir).
   */
  static async inspect(dir: string): Promise<SessionInfo[]> {
    let files: string[] = [];
    try {
      files = await readdir(dir);
    } catch {
      return [];
    }
    const out: SessionInfo[] = [];
    for (const file of files.filter((f) => f.endsWith('.jsonl'))) {
      try {
        const full = join(dir, file);
        const text = await readFile(full, 'utf8');
        let meta: SessionMeta | undefined;
        let messages = 0;
        let firstUser: string | null = null;
        for (const line of text.split('\n')) {
          if (!line.trim()) continue;
          let record: Record0;
          try {
            record = JSON.parse(line) as Record0;
          } catch {
            continue;
          }
          if (record.t === 'meta') meta = { id: record.id, createdAt: record.createdAt, cwd: record.cwd, provider: record.provider, model: record.model };
          else if (record.t === 'message') {
            messages += 1;
            if (!firstUser && record.m.role === 'user' && typeof record.m.content === 'string') {
              firstUser = record.m.content.replace(/\s+/g, ' ').trim().slice(0, 60);
            }
          }
        }
        if (meta) {
          out.push({ ...meta, bytes: Buffer.byteLength(text, 'utf8'), messages, firstUser });
        }
      } catch {
        // session illisible : ignorée
      }
    }
    return out.sort((a, b) => b.createdAt.localeCompare(a.createdAt));
  }

  /**
   * Buffer d'append : chaque record est mis en mémoire, et `flush()` écrit
   * tout en UN seul appendFile. Un appendFile par message, c'est un
   * open/write/close par message — sur une longue session, ça fait des
   * milliers de petits writes sur le SSD pour un volume total ridicule.
   * Le format reste append-only : un crash perd au pire le buffer non
   * flushé (le tour en cours), jamais une ligne à moitié écrite.
   */
  private pending: string[] = [];

  private append(record: Record0): void {
    this.pending.push(`${JSON.stringify(record)}\n`);
  }

  /** Écrit le buffer en un seul appel disque. Appelé en fin de chaque tour. */
  async flush(): Promise<void> {
    if (this.pending.length === 0) return;
    const chunk = this.pending.join('');
    this.pending.length = 0;
    await appendFile(this.file, chunk, 'utf8');
  }

  async appendMessage(message: Message): Promise<void> {
    this.messages.push(message);
    this.append({ t: 'message', m: message });
  }

  async recordUsage(usage: Usage): Promise<void> {
    this.usage = {
      inputTokens: this.usage.inputTokens + usage.inputTokens,
      outputTokens: this.usage.outputTokens + usage.outputTokens,
    };
    this.append({ t: 'usage', input: usage.inputTokens, output: usage.outputTokens });
  }

  async addNote(text: string): Promise<void> {
    this.notes.push(text);
    this.append({ t: 'note', text });
  }

  /** Log d'une commande bash (synchrone : bufferisé, écrit au prochain flush). */
  recordBash(rec: Omit<BashRecord, 'at'>): void {
    const full: BashRecord = { at: new Date().toISOString(), ...rec };
    this.bashLog.push(full);
    this.append({ t: 'bash', b: full });
  }

  /**
   * Reecrit la session apres compaction : nouveau transcript, meme identite.
   *
   * Le prompt systeme n'est JAMAIS ecrit (meme regle que `appendMessage`) : il
   * est reconstruit au demarrage par `prompt.ts`. Sans ce filtre, une session
   * compactee rejouerait un second message `system` a la reprise.
   */
  async rewrite(messages: Message[]): Promise<void> {
    await this.flush(); // ne perd pas le buffer en cours avant la réécriture
    const stored = messages.filter((m) => m.role !== 'system');
    this.messages.length = 0;
    this.messages.push(...stored);
    const lines: string[] = [JSON.stringify({ t: 'meta', ...this.meta })];
    for (const message of stored) lines.push(JSON.stringify({ t: 'message', m: message }));
    lines.push(JSON.stringify({ t: 'usage', input: this.usage.inputTokens, output: this.usage.outputTokens }));
    // Le log bash et les notes survivent à la compaction : ce sont des faits,
    // pas du transcript à résumer.
    for (const note of this.notes) lines.push(JSON.stringify({ t: 'note', text: note }));
    for (const b of this.bashLog) lines.push(JSON.stringify({ t: 'bash', b }));
    const tmp = `${this.file}.tmp`;
    await writeFile(tmp, `${lines.join('\n')}\n`, 'utf8');
    await rename(tmp, this.file);
  }
}

export function newSessionId(now = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  const stamp = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
  const rand = Math.random().toString(36).slice(2, 6);
  return `${stamp}-${rand}`;
}
