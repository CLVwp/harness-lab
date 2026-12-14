//! Le contrat d'un outil, et le garde-fou de chemins.
//!
//! Le "sandbox" de chemins n'est PAS une securite : c'est une protection contre
//! les erreurs de bonne foi (le modele ecrit `../../etc/passwd` parce qu'il a
//! mal lu un chemin). La vraie securite, c'est la couche permissions.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Journal d'une commande bash : ce qui a reellement tourne, et son cout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BashRecord {
    pub cmd: String,
    pub code: Option<i32>,
    pub ms: u128,
    pub out_bytes: usize,
    pub timed_out: bool,
}

pub struct ToolContext<'a> {
    pub cwd: PathBuf,
    /// Au-dela, la sortie est tronquee (sinon un `ls -R` mange tout le contexte).
    pub max_output_chars: usize,
    /// Ctrl+C : les outils qui lancent un process le tuent au lieu de l'attendre.
    pub abort: Option<&'a AtomicBool>,
    /// Hook de session : bash rapporte chaque commande executee.
    pub on_bash: Option<&'a dyn Fn(BashRecord)>,
}

impl ToolContext<'_> {
    pub fn new(cwd: impl Into<PathBuf>, max_output_chars: usize) -> Self {
        Self {
            cwd: cwd.into(),
            max_output_chars,
            abort: None,
            on_bash: None,
        }
    }

    pub fn aborted(&self) -> bool {
        self.abort.is_some_and(|flag| flag.load(Ordering::Relaxed))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    pub content: String,
    pub is_error: bool,
}

impl ToolResult {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
        }
    }

    pub fn err(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
        }
    }
}

/// Un outil ne panique pas : il renvoie `is_error`. Une erreur d'outil est une
/// information pour le modele, pas un crash du harness.
pub trait Tool: Send + Sync {
    /// `&'static str` : un nom d'outil est une constante, ce qui permet de le
    /// comparer dans un `match` et de l'exposer dans une table de permissions.
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn parameters(&self) -> serde_json::Value;
    /// true = lecture seule ; sert au preset de permissions et a la documentation.
    fn read_only(&self) -> bool;
    fn run(&self, args: &serde_json::Value, ctx: &ToolContext) -> ToolResult;
}

/// Empeche toute sortie de l'arborescence de travail.
pub fn resolve_inside(
    cwd: &Path,
    input: Option<&serde_json::Value>,
    label: &str,
) -> Result<PathBuf, String> {
    let raw = match input {
        Some(serde_json::Value::String(s)) if !s.is_empty() => s,
        Some(serde_json::Value::Null) | None => {
            return Err(format!("{label} doit etre une chaine non vide"));
        }
        _ => return Err(format!("{label} doit etre une chaine non vide")),
    };
    let root = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    let joined = Path::new(raw);
    let target = if joined.is_absolute() {
        normalize(joined)
    } else {
        normalize(&root.join(joined))
    };
    // `strip_prefix` reussi = le chemin est sous la racine. S'il echoue, c'est
    // qu'on est sorti (ou sur un autre volume) : refus, sauf la racine elle-meme.
    let escapes = match target.strip_prefix(&root) {
        Ok(relative) => relative
            .components()
            .any(|c| matches!(c, Component::ParentDir)),
        Err(_) => !same_path(&target, &root),
    };
    if escapes {
        return Err(format!("{label} sort du repertoire de travail: {raw}"));
    }
    Ok(target)
}

/// Chemin relatif court, pour l'affichage dans les resultats d'outils.
pub fn display_path(cwd: &Path, absolute: &Path) -> String {
    let rel = absolute.strip_prefix(cwd).unwrap_or(absolute);
    let text = rel.to_string_lossy().replace('\\', "/");
    if text.is_empty() {
        ".".to_string()
    } else {
        text
    }
}

pub fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let kept: String = text.chars().take(max_chars).collect();
    let omitted = text.chars().count() - max_chars;
    format!("{kept}\n\n[... sortie tronquee : {omitted} caracteres omis ...]")
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn same_path(a: &Path, b: &Path) -> bool {
    let (a, b) = (
        a.to_string_lossy().to_string(),
        b.to_string_lossy().to_string(),
    );
    if cfg!(windows) {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("harness-tools-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("cwd de test");
        dir
    }

    #[test]
    fn resolve_inside_refuse_de_sortir_de_l_arborescence() {
        let cwd = tmp();
        let ok = resolve_inside(&cwd, Some(&json!("src/main.rs")), "path").expect("chemin interne");
        assert!(ok.ends_with("src/main.rs") || ok.ends_with("main.rs"));
        let err = resolve_inside(&cwd, Some(&json!("../../etc/passwd")), "path")
            .expect_err("doit refuser");
        assert!(err.contains("sort du repertoire"), "{err}");
        assert!(resolve_inside(&cwd, Some(&json!(42)), "path").is_err());
        assert!(resolve_inside(&cwd, None, "path").is_err());
    }

    #[test]
    fn truncate_dit_combien_de_caracteres_ont_saute() {
        let out = truncate("abcdefghij", 4);
        assert!(out.starts_with("abcd"));
        assert!(out.contains("6 caracteres omis"), "{out}");
        assert_eq!(truncate("abc", 10), "abc");
    }
}
