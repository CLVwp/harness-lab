//! Recherche dans le code : glob + grep.
//!
//! Le point important est le BORNAGE (nombre de fichiers, taille, resultats) :
//! un outil qui renvoie 50 000 lignes detruit le contexte.

use super::types::{Tool, ToolContext, ToolResult, display_path, resolve_inside, truncate};
use regex::Regex;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

const MAX_FILES: usize = 2000;
const MAX_FILE_BYTES: u64 = 512_000;

/// Traduit un glob en expression reguliere.
///
/// Tout ce qui n'est pas `*` ou `?` est echappe, donc le motif produit ne peut
/// pas etre invalide. Le repli « ne matche rien » existe pour la regle du depot
/// (un outil ne leve pas), pas parce qu'on l'attend : c'est la seule facon
/// d'exprimer un `Regex` inerte, d'ou l'exception au lint.
#[allow(clippy::trivial_regex)]
pub fn glob_to_regexp(pattern: &str) -> Regex {
    let mut out = String::from("^");
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                if chars.get(i + 1) == Some(&'*') {
                    out.push_str(".*");
                    i += 1;
                    if chars.get(i + 1) == Some(&'/') {
                        i += 1;
                    }
                } else {
                    out.push_str("[^/]*");
                }
            }
            '?' => out.push_str("[^/]"),
            c if ".+^${}()|[]\\".contains(c) => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
        i += 1;
    }
    out.push('$');
    Regex::new(&out).unwrap_or_else(|_| Regex::new("^$").expect("regex vide"))
}

/// Parcours borne : profondeur limitee, dossiers de build ignores, fichiers
/// binaires ecartes. `on_file` renvoie false pour arreter la marche.
fn walk(root: &Path, glob: Option<&Regex>, mut on_file: impl FnMut(&Path) -> bool) {
    let mut stack = vec![root.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path
                .file_name()
                .map_or_default(|n| n.to_string_lossy().to_string());
            if path.is_dir() {
                if !super::fs::SKIP_DIRS.contains(&name.as_str()) {
                    stack.push(path);
                }
                continue;
            }
            seen += 1;
            if seen > MAX_FILES {
                return;
            }
            if let Some(glob) = glob {
                let relative = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                if !glob.is_match(&relative) {
                    continue;
                }
            }
            if !on_file(&path) {
                return;
            }
        }
    }
}

pub struct Glob;

impl Tool for Glob {
    fn name(&self) -> &'static str {
        "glob"
    }

    fn description(&self) -> &'static str {
        "Liste les fichiers dont le chemin relatif correspond a un motif glob (**/*.ts, src/*.rs...). Borne a 2000 fichiers."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Motif glob, ex: **/*.ts" },
                "path": { "type": "string", "description": "Repertoire de depart, defaut \".\"" }
            },
            "required": ["pattern"]
        })
    }

    fn read_only(&self) -> bool {
        true
    }

    fn run(&self, args: &Value, ctx: &ToolContext) -> ToolResult {
        let pattern = args
            .get("pattern")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if pattern.is_empty() {
            return ToolResult::err("pattern est vide");
        }
        let root = match resolve_inside(&ctx.cwd, args.get("path"), "path") {
            Ok(p) if p.exists() => p,
            _ => ctx.cwd.clone(),
        };
        let matcher = glob_to_regexp(pattern);
        let mut found: Vec<String> = Vec::new();
        walk(&root, Some(&matcher), |path| {
            found.push(display_path(&ctx.cwd, path));
            found.len() < MAX_FILES
        });
        found.sort();
        if found.is_empty() {
            return ToolResult::ok(format!("aucun fichier ne correspond a {pattern}"));
        }
        ToolResult::ok(truncate(
            &format!("{} fichier(s)\n{}", found.len(), found.join("\n")),
            ctx.max_output_chars,
        ))
    }
}

pub struct Grep;

impl Tool for Grep {
    fn name(&self) -> &'static str {
        "grep"
    }

    fn description(&self) -> &'static str {
        "Cherche une expression reguliere dans les fichiers du projet. Renvoie chemin:ligne: texte. Borne en nombre de resultats."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Expression reguliere (Rust regex)" },
                "path": { "type": "string", "description": "Repertoire de depart, defaut \".\"" },
                "glob": { "type": "string", "description": "Filtre de fichiers, ex: **/*.rs" },
                "max_results": { "type": "integer", "description": "Defaut 100, max 1000" }
            },
            "required": ["pattern"]
        })
    }

    fn read_only(&self) -> bool {
        true
    }

    fn run(&self, args: &Value, ctx: &ToolContext) -> ToolResult {
        let pattern = args
            .get("pattern")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let re = match Regex::new(pattern) {
            Ok(re) => re,
            Err(e) => return ToolResult::err(format!("regex invalide: {e}")),
        };
        // `try_from` : le clamp suffit a borner, mais tronquer un `u64` en
        // `usize` sur une cible 32 bits produirait une valeur absurde AVANT le
        // clamp. On borne d'abord en `u64`, puis on convertit sans perte.
        let max_results = args
            .get("max_results")
            .and_then(Value::as_u64)
            .unwrap_or(100)
            .clamp(1, 1000) as usize;
        let root = match resolve_inside(&ctx.cwd, args.get("path"), "path") {
            Ok(p) if p.exists() => p,
            _ => ctx.cwd.clone(),
        };
        let filter = args
            .get("glob")
            .and_then(Value::as_str)
            .filter(|g| !g.is_empty())
            .map(glob_to_regexp);
        let mut out: Vec<String> = Vec::new();
        walk(&root, filter.as_ref(), |path| {
            if is_binary(path) {
                return true;
            }
            let Ok(meta) = fs::metadata(path) else {
                return true;
            };
            if meta.len() > MAX_FILE_BYTES {
                return true;
            }
            let Ok(content) = fs::read_to_string(path) else {
                return true;
            };
            for (index, line) in content.lines().enumerate() {
                if re.is_match(line) {
                    out.push(format!(
                        "{}:{}: {}",
                        display_path(&ctx.cwd, path),
                        index + 1,
                        line.trim_end()
                    ));
                    if out.len() >= max_results {
                        return false;
                    }
                }
            }
            true
        });
        if out.is_empty() {
            return ToolResult::ok(format!("aucune correspondance pour {pattern}"));
        }
        ToolResult::ok(truncate(
            &format!("{} resultat(s)\n{}", out.len(), out.join("\n")),
            ctx.max_output_chars,
        ))
    }
}

const BINARY_EXT: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "ico", "pdf", "zip", "gz", "7z", "exe", "dll", "so",
    "dylib", "bin", "woff", "woff2", "ttf", "mp4", "mp3", "sqlite", "db", "class", "jar", "wasm",
    "lock",
];

fn is_binary(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| BINARY_EXT.contains(&ext.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::path::PathBuf;

    struct Dir(PathBuf);

    impl Dir {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("harness-search-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("cwd");
            Self(dir)
        }

        fn write(&self, rel: &str, content: &str) {
            let path = self.0.join(rel);
            fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            fs::write(path, content).expect("file");
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn glob_convertit_etoiles_et_points() {
        let re = glob_to_regexp("**/*.rs");
        assert!(re.is_match("src/main.rs"));
        assert!(!re.is_match("src/main.mjs"), "l'extension compte");
        let one = glob_to_regexp("src/?.rs");
        assert!(one.is_match("src/a.rs"));
        assert!(!one.is_match("src/ab.rs"), "? = un seul caractere");
    }

    #[test]
    fn glob_liste_les_fichiers_et_ignore_les_dossiers_de_build() {
        let dir = Dir::new("glob");
        dir.write("src/a.rs", "");
        dir.write("src/deep/b.rs", "");
        dir.write("target/generated.rs", "");
        let out = Glob.run(
            &json!({"pattern": "**/*.rs"}),
            &ToolContext::new(&dir.0, 10_000),
        );
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("src/a.rs"), "{}", out.content);
        assert!(out.content.contains("src/deep/b.rs"));
        assert!(!out.content.contains("target/"), "{}", out.content);
    }

    #[test]
    fn grep_renvoie_chemin_ligne_et_respecte_max_results() {
        let dir = Dir::new("grep");
        dir.write("a.txt", "rien\nle mot ici\nencore le mot\n");
        dir.write("sous/b.txt", "le mot partout\n");
        let c = ToolContext::new(&dir.0, 10_000);
        let out = Grep.run(&json!({"pattern": "le mot"}), &c);
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("a.txt:2:"), "{}", out.content);
        assert!(
            out.content.contains("sous/b.txt:1:") || out.content.contains("sous\\b.txt:1:"),
            "{}",
            out.content
        );

        let capped = Grep.run(&json!({"pattern": "le mot", "max_results": 1}), &c);
        assert_eq!(
            capped.content.lines().count(),
            2,
            "1 resultat = entete + 1 ligne : {}",
            capped.content
        );
    }

    #[test]
    fn grep_signale_une_regex_invalide_au_lieu_de_crasher() {
        let dir = Dir::new("grep-bad");
        let out = Grep.run(&json!({"pattern": "("}), &ToolContext::new(&dir.0, 10_000));
        assert!(out.is_error);
        assert!(out.content.contains("regex invalide"));
    }

    #[test]
    fn les_extensions_binaires_sont_ignorees() {
        assert!(is_binary(Path::new("a.png")));
        assert!(is_binary(Path::new("a.PNG")));
        assert!(!is_binary(Path::new("a.rs")));
        assert_eq!(Path::new("x").extension().and_then(OsStr::to_str), None);
    }
}
