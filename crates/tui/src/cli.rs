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
    let mut cfg = AppConfig::from_env();
    let mut prompt = None;
    let mut help = false;
    let mut no_session = false;
    let mut mode_override: Option<PermissionMode> = None;
    let mut index = 0;

    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "-h" | "--help" => help = true,
            "-p" | "--print" => prompt = Some(value(args, &mut index, arg)?),
            "--provider" => {
                let raw = value(args, &mut index, arg)?;
                cfg.provider.id = ProviderId::parse(&raw)
                    .ok_or_else(|| format!("provider inconnu: {raw} (ollama, openai, mock)"))?;
            }
            "--model" => cfg.provider.model = Some(value(args, &mut index, arg)?),
            "--base-url" => cfg.provider.base_url = Some(value(args, &mut index, arg)?),
            "--api-key" => cfg.provider.api_key = Some(value(args, &mut index, arg)?),
            "--resume" => cfg.session = Some(value(args, &mut index, arg)?),
            "--cwd" => {
                let dir = PathBuf::from(value(args, &mut index, arg)?);
                if !dir.is_dir() {
                    return Err(format!("{} n'est pas un dossier", dir.display()));
                }
                cfg.cwd = dir;
            }
            // `try_from` : un `--max-steps` a 2^40 tient dans un `u64` mais pas
            // dans un `usize` 32 bits, et une troncature donnerait une limite
            // absurde sans le dire.
            "--max-steps" => {
                cfg.max_steps = usize::try_from(number(args, &mut index, arg)?)
                    .map_err(|_| format!("{arg} depasse la taille d'un usize"))?;
            }
            "--context-budget" => cfg.context_budget = number(args, &mut index, arg)?,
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

    if let Some(mode) = mode_override {
        cfg.mode = mode;
    }
    if no_session {
        cfg.session = None;
        cfg.persist = false;
    }
    Ok(Cli { cfg, prompt, help })
}

fn number(args: &[String], index: &mut usize, name: &str) -> Result<u64, String> {
    let raw = value(args, index, name)?;
    raw.parse::<u64>()
        .map_err(|_| format!("{name} attend un nombre, pas {raw}"))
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
