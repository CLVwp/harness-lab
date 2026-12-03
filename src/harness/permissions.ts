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

export type PermissionPolicy = {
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

export function createPolicy(mode: 'default' | 'read-only' | 'yolo' = 'default'): PermissionPolicy {
  if (mode === 'read-only') {
    return { default: 'deny', tools: { read_file: 'allow', list_dir: 'allow', glob: 'allow', grep: 'allow' } };
  }
  if (mode === 'yolo') {
    return { default: 'allow', tools: { delete_file: 'ask' } };
  }
  return {
    default: 'ask',
    tools: {
      read_file: 'allow',
      list_dir: 'allow',
      glob: 'allow',
      grep: 'allow',
      write_file: 'ask',
      edit_file: 'ask',
      delete_file: 'ask',
      bash: 'ask',
    },
  };
}
