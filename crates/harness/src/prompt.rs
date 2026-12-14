//! Le prompt systeme.
//!
//! Un harness se juge d'abord la-dessus. Un prompt efficace est court, factuel,
//! et donne : ou on est, ce qu'on peut faire, comment travailler, et ce qui est
//! interdit. Les longues listes de regles se diluent.
//!
//! On charge aussi `AGENTS.md` s'il existe : c'est le point d'entree standard
//! pour les conventions d'un depot.

use crate::platform::Platform;
use crate::tools::ToolRegistry;
use std::path::Path;

/// Charge AGENTS.md (tronque) s'il existe a la racine du projet.
pub fn load_agents_md(cwd: &Path, max_chars: usize) -> Option<String> {
    let file = cwd.join("AGENTS.md");
    let text = std::fs::read_to_string(&file).ok()?.trim().to_string();
    if text.is_empty() {
        return None;
    }
    if text.chars().count() > max_chars {
        let cut: String = text.chars().take(max_chars).collect();
        return Some(format!("{cut}\n[... AGENTS.md tronque ...]"));
    }
    Some(text)
}

/// Un jeu d'options en lecture seule, compose uniquement de references :
/// `Copy` documente qu'il est gratuit a passer par valeur.
#[derive(Clone, Copy)]
pub struct PromptOptions<'a> {
    pub cwd: &'a Path,
    pub registry: &'a ToolRegistry,
    pub platform: &'a Platform,
    pub model: &'a str,
    pub provider: &'a str,
    pub extra: Option<&'a str>,
}

pub fn build_system_prompt(opts: PromptOptions<'_>) -> String {
    let read_only: Vec<String> = opts
        .registry
        .tools()
        .iter()
        .filter(|tool| tool.read_only())
        .map(|tool| tool.name().to_string())
        .collect();
    let mutating: Vec<String> = opts
        .registry
        .tools()
        .iter()
        .filter(|tool| !tool.read_only())
        .map(|tool| tool.name().to_string())
        .collect();

    let mut sections: Vec<String> = Vec::new();
    sections.push("Tu es un agent de code qui travaille dans le repertoire courant. Tu agis, tu ne discutes pas : tu lis avant d'ecrire, tu verifies apres avoir modifie.".to_string());
    sections.push(format!(
        "## Environnement\n{}\nprojet: {}\n",
        opts.platform.summary(),
        opts.cwd.display()
    ));
    sections.push(format!(
        "## Outils\nlecture: {}\necriture: {}\n\nRegroupe les lectures independantes dans la meme reponse (jusqu'a quatre en parallele). Attends les resultats avant un appel qui en depend.\nUn outil renvoie toujours du texte. Une sortie tronquee est signalee : relance avec offset/limit plutot que de recopier.",
        read_only.join(", "),
        mutating.join(", ")
    ));
    sections.push(
        "## Methode\n1. Chercher (grep/glob) avant de lire, lire avant d'ecrire.\n2. Un changement a la fois, puis verifier (test, build, relecture).\n3. Ne jamais inventer un chemin ou une API : lire le fichier.\n4. Si un outil echoue, changer d'approche au lieu de rejouer la meme commande.\n5. Reponse finale courte : ce qui a change, ce qui reste."
            .to_string(),
    );
    sections.push(format!(
        "## Interdits\n- `git push`, `git reset --hard`, suppression recursive large : demander.\n- Ecrire hors de {} : refuse par le harness.\n- Inventer une sortie d'outil.",
        opts.cwd.display()
    ));
    if let Some(extra) = opts.extra
        && !extra.trim().is_empty()
    {
        sections.push(format!("## Consignes supplementaires\n{}", extra.trim()));
    }
    if let Some(agents) = load_agents_md(opts.cwd, 8000) {
        sections.push(format!("## AGENTS.md\n{agents}"));
    }
    sections.push(format!("modele: {} ({})", opts.model, opts.provider));
    sections.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::detect;
    use crate::tools::{ToolRegistry, default_tools};

    #[test]
    fn le_prompt_dit_ou_on_est_et_ce_qu_on_peut_faire() {
        let registry = ToolRegistry::new(default_tools()).expect("registre");
        let cwd = std::env::temp_dir();
        let platform = detect(&cwd);
        let prompt = build_system_prompt(PromptOptions {
            cwd: &cwd,
            registry: &registry,
            platform: &platform,
            model: "mock-1",
            provider: "mock",
            extra: Some("reponds en francais"),
        });
        assert!(prompt.contains("## Environnement"));
        assert!(
            prompt.contains("lecture: read_file"),
            "les outils de lecture sont listes"
        );
        assert!(
            prompt.contains("ecriture:"),
            "les outils d'ecriture sont listes"
        );
        assert!(prompt.contains("reponds en francais"));
        assert!(prompt.contains("mock-1"));
        assert!(
            !prompt.contains("AGENTS.md\n"),
            "pas de section AGENTS.md sans fichier"
        );
    }

    #[test]
    fn agents_md_est_charge_et_tronque() {
        let dir = std::env::temp_dir().join(format!("harness-prompt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("AGENTS.md"), "convention: zero dependance").expect("write");
        let loaded = load_agents_md(&dir, 100).expect("AGENTS.md");
        assert!(loaded.contains("zero dependance"));

        std::fs::write(dir.join("AGENTS.md"), "x".repeat(500)).expect("write");
        let truncated = load_agents_md(&dir, 50).expect("AGENTS.md");
        assert!(truncated.contains("tronque"), "{truncated}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
