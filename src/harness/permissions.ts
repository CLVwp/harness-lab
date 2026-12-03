/**
 * COUCHE 9 — Permissions.
 *
 * C'est LA difference entre un chatbot qui ecrit des fichiers et un outil qu'on
 * ose laisser tourner. Trois niveaux par outil : allow / ask / deny, plus une
 * escalation automatique pour les commandes qu'on ne veut jamais voir passer
 * silencieusement (git push, rm -rf, script distant pipe dans un shell...).
 *
 * ⚠️ Un denylist ne remplace pas un sandbox. C'est un garde-fou contre la
 * hate, pas contre un adversaire.
 */

export type Decision = 'allow' | 'deny' | 'ask';

/**
 * Modes, du plus prudent au plus permissif. C'est la seule chose que
 * l'utilisateur pilote : la politique par outil en decoule.
 */
export type PermissionMode = 'read-only' | 'default' | 'accept' | 'auto';

export const MODE_INFO: Record<PermissionMode, string> = {
  'read-only': 'lecture seule, aucune modification',
  default: 'lecture libre, ecriture et bash sur approbation',
  accept: 'ecriture de fichiers libre, bash sur approbation',
  auto: 'tout autorise, sauf suppression et commandes sensibles (git push, rm -rf...)',
};

export type PermissionPolicy = {
  /** Mode courant. Modifie par /mode, et lit par l'UI. */
  mode: PermissionMode;
  default: Decision;
  tools: Record<string, Decision>;
};

export type ApprovalRequest = {
  tool: string;
  args: Record<string, unknown>;
  danger?: string;
};

export type Approver = (req: ApprovalRequest) => Promise<boolean>;

export type PermissionResult = { allowed: boolean; reason?: string };

const DANGEROUS: { test: RegExp; reason: string }[] = [
  { test: /\brm\s+(-[a-zA-Z]*[rf][a-zA-Z]*\s+)+(\/|~|\$HOME|\*)/, reason: 'suppression recursive large' },
  { test: /\bgit\s+push\b/, reason: 'git push (ecrit sur un depot distant)' },
  { test: /\bgit\s+reset\s+--hard\b/, reason: 'git reset --hard (perte de travail local)' },
  { test: /\bgit\s+clean\s+-[a-zA-Z]*[fd]/, reason: 'git clean (suppression de fichiers non suivis)' },
  { test: /\b(curl|wget)\b[^|]*\|\s*(sudo\s+)?(ba|z|da)?sh/, reason: 'script distant execute' },
  { test: /\b(shutdown|reboot|mkfs|diskpart|format\s+[a-z]:)/i, reason: 'operation systeme destructive' },
  { test: /\b(del|rd|rmdir)\s+\/[sq]/i, reason: 'suppression Windows recursive' },
  { test: /\b(npm|yarn|pnpm)\s+publish\b/, reason: 'publication de paquet' },
  { test: /\bdocker\s+(rm|rmi|system\s+prune)\b/, reason: 'suppression de ressources docker' },
];

export function dangerReason(tool: string, args: Record<string, unknown>): string | undefined {
  const text = JSON.stringify(args).toLowerCase();
  if (tool !== 'bash' && tool !== 'run_shell') return undefined;
  const command = String(args.command ?? '');
  for (const rule of DANGEROUS) {
    if (rule.test.test(command)) return rule.reason;
  }
  return text.includes('rm -rf /') ? 'suppression recursive large' : undefined;
}

export async function authorize(opts: {
  policy: PermissionPolicy;
  tool: string;
  args: Record<string, unknown>;
  approve?: Approver;
  /** Mode non interactif : 'ask' devient 'deny' (personne pour repondre). */
  nonInteractive?: boolean;
}): Promise<PermissionResult> {
  const base = opts.policy.tools[opts.tool] ?? opts.policy.default;
  const danger = dangerReason(opts.tool, opts.args);

  let decision: Decision = base;
  let reason: string | undefined;

  if (danger && base === 'allow') {
    decision = 'ask';
    reason = reason ?? `action sensible: ${danger}`;
  }

  if (decision === 'allow') return { allowed: true };
  if (decision === 'deny') return { allowed: false, reason: reason ?? 'outil interdit par la politique' };

  if (opts.nonInteractive || !opts.approve) {
    return { allowed: false, reason: `approbation requise mais impossible (${danger ?? opts.tool})` };
  }
  const granted = await opts.approve({ tool: opts.tool, args: opts.args, danger });
  return granted
    ? { allowed: true }
    : { allowed: false, reason: `refuse par l'utilisateur${danger ? ` (${danger})` : ''}` };
}

const READ_TOOLS = { read_file: 'allow', list_dir: 'allow', glob: 'allow', grep: 'allow' } as const;

/** Alias acceptes a la saisie (`yolo`, `plan`, `edits`...). */
export function normalizeMode(value: string): PermissionMode | undefined {
  const v = value.trim().toLowerCase();
  if (v === 'read-only' || v === 'readonly' || v === 'ro' || v === 'plan') return 'read-only';
  if (v === 'default' || v === 'ask' || v === 'normal') return 'default';
  if (v === 'accept' || v === 'accept-edits' || v === 'edits' || v === 'write') return 'accept';
  if (v === 'auto' || v === 'yolo' || v === 'bypass') return 'auto';
  return undefined;
}

export function createPolicy(mode: PermissionMode | string = 'default'): PermissionPolicy {
  const resolved = normalizeMode(String(mode)) ?? 'default';
  switch (resolved) {
    case 'read-only':
      return { mode: resolved, default: 'deny', tools: { ...READ_TOOLS } };
    case 'accept':
      return { mode: resolved, default: 'ask', tools: { ...READ_TOOLS, write_file: 'allow', edit_file: 'allow', delete_file: 'ask', bash: 'ask' } };
    case 'auto':
      // Suppression a part : irreversible, et rien n'oblige a la faire sans
      // regarder. Le reste passe, les motifs dangereux restent escalades.
      return { mode: resolved, default: 'allow', tools: { delete_file: 'ask' } };
    default:
      return {
        mode: 'default',
        default: 'ask',
        tools: {
          ...READ_TOOLS,
          write_file: 'ask',
          edit_file: 'ask',
          delete_file: 'ask',
          bash: 'ask',
        },
      };
  }
}

/**
 * Change le mode SUR PLACE : agent, REPL et UI partagent la meme reference,
 * donc personne n'a besoin d'etre notifie.
 */
export function setMode(policy: PermissionPolicy, mode: PermissionMode): void {
  const next = createPolicy(mode);
  policy.mode = next.mode;
  policy.default = next.default;
  policy.tools = next.tools;
}
