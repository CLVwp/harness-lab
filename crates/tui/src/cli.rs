//! Arguments de la ligne de commande, sans dependance.
//!
//! `clap` ferait 300 Ko de code compile pour lire huit drapeaux. Un `match` sur
//! les arguments suffit, et on garde la regle du depot : zero dependance
//! inutile.

use crate::config::AppConfig;
use harness::permissions::PermissionMode;
use harness_core::providers::ProviderId;
use std::path::PathBuf;

pub const HELP: &str = "harness \u{2014} agent de code minimal, en couches (Rust)

Usage:
  harness                       TUI (terminal interactif)
  harness -p \"ta demande\"        mode non interactif : reponse sur stdout puis sortie
  harness --resume <id>         reprendre une session en TUI
  harness --tick                lancer les bots cron dus cette minute UTC
  harness --emit <action>       déclencher les bots liés à action:nom

Options:
  --provider <ollama|openai|mock>  provider d'inference
  --model <nom>                    modele
  --base-url <url>                 endpoint (OLLAMA_BASE_URL / OPENAI_BASE_URL)
  --api-key <cle>                  cle API (OPENAI_API_KEY)
  -p, --print <prompt>             executer puis sortir
  --resume <id>                    reprendre une session existante
  --cwd <dir>                      repertoire de travail
  --max-steps <n>                  iterations max de la boucle (defaut 20)
  --context-budget <n>             plafond total de tokens (defaut 30000)
  --mode <mode>                    permissions: default | accept | auto | read-only
  --read-only                      alias de --mode read-only
  --yolo                           alias de --mode auto
  --no-session                     ne pas persister la session
  -h, --help                       cette aide";

pub struct Cli {
    pub cfg: AppConfig,
    /// `Some` = mode non interactif : on repond puis on sort.
    pub prompt: Option<String>,
    pub trigger: Option<String>,
    pub help: bool,
}

fn value(args: &[String], index: &mut usize, name: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{name} attend une valeur"))
}

/// Analyse les arguments. Renvoie `Err` avec un message court : l'utilisateur
/// n'a pas besoin d'une trace, juste de la faute de frappe.
pub fn parse(args: &[String]) -> Result<Cli, String> {
    // Resoudre le provider et la racine avant leurs valeurs derivees
    // (URL, modele et repertoire des sessions), quel que soit l'ordre des options.
    let mut provider = None;
    let mut cwd = None;
    let mut model = None;
    let mut base_url = None;
    let mut api_key = None;
    let mut session = None;
    let mut max_steps = None;
    let mut context_budget = None;
    let mut prompt = None;
    let mut trigger = None;
    let mut help = false;
    let mut no_session = false;
    let mut mode_override: Option<PermissionMode> = None;
    let mut index = 0;

    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "-h" | "--help" => help = true,
            "-p" | "--print" => prompt = Some(value(args, &mut index, arg)?),
            "--tick" | "--emit" => {
                if trigger.is_some() {
                    return Err("Choisir un seul déclencheur".into());
                }
                trigger = Some(if arg == "--tick" {
                    String::new()
                } else {
                    let event = format!("action:{}", value(args, &mut index, arg)?);
                    harness::workspace::check_event(&event)?;
                    event
                });
            }
            "--provider" => {
                let raw = value(args, &mut index, arg)?;
                provider =
                    Some(ProviderId::parse(&raw).ok_or_else(|| {
                        format!("provider inconnu: {raw} (ollama, openai, mock)")
                    })?);
            }
            "--model" => model = Some(value(args, &mut index, arg)?),
            "--base-url" => base_url = Some(value(args, &mut index, arg)?),
            "--api-key" => api_key = Some(value(args, &mut index, arg)?),
            "--resume" => session = Some(value(args, &mut index, arg)?),
            "--cwd" => {
                let dir = PathBuf::from(value(args, &mut index, arg)?);
                if !dir.is_dir() {
                    return Err(format!("{} n'est pas un dossier", dir.display()));
                }
                cwd = Some(dir);
            }
            // `try_from` : un `--max-steps` a 2^40 tient dans un `u64` mais pas
            // dans un `usize` 32 bits, et une troncature donnerait une limite
            // absurde sans le dire.
            "--max-steps" => {
                max_steps = Some(
                    usize::try_from(number(args, &mut index, arg)?)
                        .map_err(|_| format!("{arg} depasse la taille d'un usize"))?,
                );
            }
            "--context-budget" => context_budget = Some(number(args, &mut index, arg)?),
            "--mode" => {
                let raw = value(args, &mut index, arg)?;
                mode_override = Some(PermissionMode::parse(&raw).ok_or_else(|| {
                    format!("mode inconnu: {raw} (default, accept, auto, read-only)")
                })?);
            }
            "--read-only" => mode_override = Some(PermissionMode::ReadOnly),
            "--yolo" => mode_override = Some(PermissionMode::Auto),
            "--no-session" => no_session = true,
            other => return Err(format!("argument inconnu: {other}")),
        }
        index += 1;
    }

    let mut cfg = AppConfig::from_env(provider, cwd);
    cfg.provider.model = model.or(cfg.provider.model);
    cfg.provider.base_url = base_url.or(cfg.provider.base_url);
    cfg.provider.api_key = api_key.or(cfg.provider.api_key);
    cfg.session = session.or(cfg.session);
    cfg.max_steps = max_steps.unwrap_or(cfg.max_steps);
    cfg.context_budget = context_budget.unwrap_or(cfg.context_budget);
    cfg.mode = mode_override.unwrap_or(cfg.mode);
    if !help && cfg.context_budget.saturating_sub(cfg.reserve_output) < 1000 {
        return Err("budget insuffisant : prevoir la reserve de sortie + 1000 tokens".into());
    }
    if !help
        && cfg.provider.id == ProviderId::Ollama
        && cfg
            .provider
            .num_ctx
            .is_some_and(|n| n <= cfg.context_budget)
    {
        return Err("OLLAMA_CONTEXT_LENGTH doit depasser le budget de contexte".into());
    }
    if no_session {
        cfg.session = None;
        cfg.persist = false;
    }
    if trigger.is_some() && (prompt.is_some() || cfg.session.is_some()) {
        return Err("Les bots utilisent leur propre session, sans -p ni --resume".into());
    }
    Ok(Cli {
        cfg,
        prompt,
        help,
        trigger,
    })
}

fn number(args: &[String], index: &mut usize, name: &str) -> Result<u64, String> {
    let raw = value(args, index, name)?;
    raw.parse::<u64>()
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| format!("{name} attend un entier positif, pas {raw}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn les_drapeaux_courts_et_longs_donnent_la_meme_configuration() {
        let cli = parse(&args(&[
            "-p",
            "lis a.rs",
            "--provider",
            "mock",
            "--max-steps",
            "3",
            "--yolo",
        ]))
        .expect("arguments valides");
        assert_eq!(cli.prompt.as_deref(), Some("lis a.rs"));
        assert_eq!(cli.cfg.provider.id, ProviderId::Mock);
        assert_eq!(cli.cfg.max_steps, 3);
        assert_eq!(cli.cfg.mode, PermissionMode::Auto);

        let long = parse(&args(&["--print", "x", "--read-only"])).expect("arguments valides");
        assert_eq!(long.cfg.mode, PermissionMode::ReadOnly);
    }

    #[test]
    fn cli_overrides_are_order_independent() {
        let cli = parse(&args(&["--model", "local", "--provider", "mock"])).unwrap();
        assert_eq!(cli.cfg.provider.model.as_deref(), Some("local"));
        assert!(cli.cfg.provider.base_url.is_none());
        assert!(parse(&args(&["--max-steps", "0"])).is_err());
        assert!(parse(&args(&["--context-budget", "999"])).is_err());
    }

    #[test]
    fn une_valeur_manquante_ou_un_drapeau_inconnu_est_une_erreur_claire() {
        assert!(
            parse(&args(&["--model"]))
                .err()
                .expect("valeur manquante")
                .contains("--model")
        );
        assert!(
            parse(&args(&["--nope"]))
                .err()
                .expect("inconnu")
                .contains("--nope")
        );
        assert!(
            parse(&args(&["--mode", "bancal"]))
                .err()
                .expect("mode")
                .contains("bancal")
        );
    }
}
