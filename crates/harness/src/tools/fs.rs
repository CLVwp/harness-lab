//! Outils fichiers : les plus utilises par un agent de code.
//!
//! Detail pedagogique : `read_file` renvoie des numeros de ligne. Un LLM se
//! repere beaucoup mieux dans un fichier numerote, et ca permet a `edit_file`
//! de cibler une zone precise avec du texte exact.

use super::types::{Tool, ToolContext, ToolResult, display_path, resolve_inside, truncate};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

/// `usize::try_from` et pas `as usize` : les arguments viennent du modele et
/// `u64` ne tient pas dans un `usize` sur une cible 32 bits. En cas de debordement
/// on retombe sur le defaut plutot que de tronquer silencieusement (une valeur
/// tronquee ferait lire une plage qui n'a rien a voir).
fn num(args: &Value, key: &str, fallback: usize) -> usize {
    args.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(fallback)
}

fn text(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Ecriture atomique : fichier temporaire dans le meme repertoire puis rename.
/// Un crash entre les deux laisse l'ancien fichier intact, jamais un fichier a
/// moitie ecrit.
fn write_atomic(file: &Path, content: &str) -> std::io::Result<usize> {
    let tmp = file.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&tmp, content)?;
    fs::rename(&tmp, file)?;
    Ok(content.len())
}

pub struct ReadFile;

impl Tool for ReadFile {
    fn name(&self) -> &'static str {
        "read_file"
    }

    fn description(&self) -> &'static str {
        "Lit un fichier texte du projet. Renvoie le contenu avec numeros de ligne. Utiliser offset/limit pour les gros fichiers."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Chemin relatif au repertoire de travail" },
                "offset": { "type": "integer", "description": "Premiere ligne (0-indexee), defaut 0" },
                "limit": { "type": "integer", "description": "Nombre de lignes max, defaut 400" }
            },
            "required": ["path"]
        })
    }

    fn read_only(&self) -> bool {
        true
    }

    fn run(&self, args: &Value, ctx: &ToolContext) -> ToolResult {
        let file = match resolve_inside(&ctx.cwd, args.get("path"), "path") {
            Ok(p) => p,
            Err(e) => return ToolResult::err(e),
        };
        let info = match fs::metadata(&file) {
            Ok(i) => i,
            Err(e) => return ToolResult::err(format!("{}: {e}", display_path(&ctx.cwd, &file))),
        };
        if info.is_dir() {
            return ToolResult::err(format!(
                "{} est un repertoire, utiliser list_dir",
                text(args, "path")
            ));
        }
        if info.len() > 2_000_000 {
            return ToolResult::err(format!(
                "fichier trop gros ({} octets), utiliser offset/limit",
                info.len()
            ));
        }
        let raw = match fs::read_to_string(&file) {
            Ok(r) => r,
            Err(e) => return ToolResult::err(format!("lecture impossible: {e}")),
        };
        let lines: Vec<&str> = raw.split('\n').collect();
        let offset = num(args, "offset", 0);
        let limit = num(args, "limit", 400).max(1);
        let slice: Vec<&str> = lines.iter().skip(offset).take(limit).copied().collect();
        let width = (offset + slice.len()).to_string().len();
        let body = slice
            .iter()
            .enumerate()
            .map(|(i, line)| format!("{:>width$}| {line}", offset + i + 1, width = width))
            .collect::<Vec<_>>()
            .join("\n");
        let more = if offset + slice.len() < lines.len() {
            format!(
                "\n[... {} lignes restantes, relancer avec offset={} ...]",
                lines.len() - offset - slice.len(),
                offset + slice.len()
            )
        } else {
            String::new()
        };
        let shown = display_path(&ctx.cwd, &file);
        ToolResult::ok(truncate(
            &format!("{shown} ({} lignes)\n{body}{more}", lines.len()),
            ctx.max_output_chars,
        ))
    }
}

pub struct WriteFile;

impl Tool for WriteFile {
    fn name(&self) -> &'static str {
        "write_file"
    }

    fn description(&self) -> &'static str {
        "Ecrit un fichier entier (cree les repertoires manquants). Ecraser un fichier existant remplace tout son contenu."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Chemin relatif du fichier a ecrire" },
                "content": { "type": "string", "description": "Contenu complet du fichier" }
            },
            "required": ["path", "content"]
        })
    }

    fn read_only(&self) -> bool {
        false
    }

    fn run(&self, args: &Value, ctx: &ToolContext) -> ToolResult {
        let file = match resolve_inside(&ctx.cwd, args.get("path"), "path") {
            Ok(p) => p,
            Err(e) => return ToolResult::err(e),
        };
        let Some(content) = args.get("content").and_then(Value::as_str) else {
            return ToolResult::err("content doit etre une chaine");
        };
        let shown = display_path(&ctx.cwd, &file);
        // L'ancien contenu sert deux fois : au no-op, et au diff. Un fichier
        // absent est un contenu vide — c'est la verite, pas une erreur.
        let previous = fs::read_to_string(&file).unwrap_or_default();
        // No-op : contenu identique -> zero ecriture disque.
        if previous == content {
            return ToolResult::ok(format!(
                "{shown} inchange (contenu identique, rien d'ecrit sur le disque)"
            ));
        }
        if let Some(parent) = file.parent()
            && let Err(e) = fs::create_dir_all(parent)
        {
            return ToolResult::err(format!("repertoire impossible a creer: {e}"));
        }
        match write_atomic(&file, content) {
            // Le diff part avec le resultat : c'est ce que le modele relit pour
            // verifier son ecriture, et ce que la TUI replie a l'ecran. Il ne
            // vit nulle part ailleurs, donc il n'y a rien a re-deduire plus tard.
            Ok(bytes) => ToolResult::ok(format!(
                "ecrit {shown} ({bytes} octets)\n{}",
                super::diff::unified(&shown, &previous, content, 1, super::diff::CAP)
            )),
            Err(e) => ToolResult::err(format!("ecriture impossible: {e}")),
        }
    }
}

pub struct EditFile;

impl Tool for EditFile {
    fn name(&self) -> &'static str {
        "edit_file"
    }

    fn description(&self) -> &'static str {
        "Remplace un extrait exact de texte dans un fichier. old_string doit apparaitre exactement une fois (sinon erreur). Pour tout remplacer, replace_all=true."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string" },
                "old_string": { "type": "string", "description": "Texte exact a remplacer, espaces et indentation compris" },
                "new_string": { "type": "string", "description": "Texte de remplacement (peut etre vide pour supprimer)" },
                "replace_all": { "type": "boolean", "description": "Remplacer toutes les occurrences, defaut false" }
            },
            "required": ["path", "old_string", "new_string"]
        })
    }

    fn read_only(&self) -> bool {
        false
    }

    fn run(&self, args: &Value, ctx: &ToolContext) -> ToolResult {
        let file = match resolve_inside(&ctx.cwd, args.get("path"), "path") {
            Ok(p) => p,
            Err(e) => return ToolResult::err(e),
        };
        let old = text(args, "old_string");
        let new = text(args, "new_string");
        if old.is_empty() {
            return ToolResult::err("old_string ne peut pas etre vide");
        }
        let shown = display_path(&ctx.cwd, &file);
        let current = match fs::read_to_string(&file) {
            Ok(c) => c,
            Err(e) => return ToolResult::err(format!("lecture impossible de {shown}: {e}")),
        };
        let occurrences = current.matches(&old).count();
        if occurrences == 0 {
            return ToolResult::err(format!(
                "old_string introuvable dans {shown}. Relire le fichier avant de reessayer."
            ));
        }
        let replace_all = args
            .get("replace_all")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if occurrences > 1 && !replace_all {
            return ToolResult::err(format!(
                "old_string apparait {occurrences} fois dans {shown} ; ajouter du contexte ou utiliser replace_all=true"
            ));
        }
        let next = if replace_all {
            current.replace(&old, &new)
        } else {
            current.replacen(&old, &new, 1)
        };
        if next == current {
            return ToolResult::ok(format!(
                "{shown} inchange (remplacement identique, rien d'ecrit sur le disque)"
            ));
        }
        // Le premier remplacement est forcement le premier `find` : le diff
        // pointe la bonne ligne dans le fichier, pas la ligne 1 du fragment.
        let line = current[..current.find(&old).unwrap_or(0)]
            .matches('\n')
            .count()
            + 1;
        match write_atomic(&file, &next) {
            Ok(_) => ToolResult::ok(format!(
                "modifie {shown} ({} remplacement(s))\n{}",
                if replace_all { occurrences } else { 1 },
                super::diff::unified(&shown, &old, &new, line, super::diff::CAP)
            )),
            Err(e) => ToolResult::err(format!("ecriture impossible: {e}")),
        }
    }
}

pub struct ListDir;

pub const SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    ".harness",
    "dist",
    "build",
    "target",
    "__pycache__",
    ".venv",
];

impl Tool for ListDir {
    fn name(&self) -> &'static str {
        "list_dir"
    }

    fn description(&self) -> &'static str {
        "Liste un repertoire (recursif, profondeur limitee). Ignore node_modules, .git et les dossiers de build."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Repertoire relatif, defaut \".\"" },
                "depth": { "type": "integer", "description": "Profondeur max, defaut 2" }
            }
        })
    }

    fn read_only(&self) -> bool {
        true
    }

    fn run(&self, args: &Value, ctx: &ToolContext) -> ToolResult {
        let dir = match resolve_inside(&ctx.cwd, args.get("path"), "path") {
            Ok(p) => p,
            Err(e) => return ToolResult::err(e),
        };
        let dir = if dir.exists() { dir } else { ctx.cwd.clone() };
        let depth = num(args, "depth", 2).min(6);
        let mut lines: Vec<String> = vec![format!("{}/", display_path(&ctx.cwd, &dir))];
        walk(&dir, 1, depth, &mut lines);
        ToolResult::ok(truncate(&lines.join("\n"), ctx.max_output_chars))
    }
}

fn walk(dir: &Path, level: usize, depth: usize, lines: &mut Vec<String>) {
    if level > depth || lines.len() > 400 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<(bool, PathBuf)> = entries
        .flatten()
        .map(|entry| (entry.path().is_dir(), entry.path()))
        .filter(|(_, path)| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_none_or(|name| !SKIP_DIRS.contains(&name))
        })
        .collect();
    // Repertoires d'abord, puis alphabetique : c'est l'ordre qu'un humain attend.
    items.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.file_name().cmp(&b.1.file_name()))
    });
    for (is_dir, path) in items {
        let name = path
            .file_name()
            .map_or_default(|n| n.to_string_lossy().to_string());
        let indent = "  ".repeat(level);
        if is_dir {
            lines.push(format!("{indent}{name}/"));
            walk(&path, level + 1, depth, lines);
        } else {
            lines.push(format!("{indent}{name}"));
        }
        if lines.len() > 400 {
            lines.push("[... listing tronque ...]".to_string());
            return;
        }
    }
}

pub struct DeleteFile;

impl Tool for DeleteFile {
    fn name(&self) -> &'static str {
        "delete_file"
    }

    fn description(&self) -> &'static str {
        "Supprime un fichier (pas un repertoire). Action irreversible : a utiliser avec parcimonie."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"]
        })
    }

    fn read_only(&self) -> bool {
        false
    }

    fn run(&self, args: &Value, ctx: &ToolContext) -> ToolResult {
        let file = match resolve_inside(&ctx.cwd, args.get("path"), "path") {
            Ok(p) => p,
            Err(e) => return ToolResult::err(e),
        };
        let shown = display_path(&ctx.cwd, &file);
        match fs::metadata(&file) {
            Ok(info) if info.is_dir() => {
                ToolResult::err("delete_file ne supprime pas les repertoires")
            }
            Ok(_) => match fs::remove_file(&file) {
                Ok(()) => ToolResult::ok(format!("supprime {shown}")),
                Err(e) => ToolResult::err(format!("suppression impossible: {e}")),
            },
            Err(e) => ToolResult::err(format!("{shown}: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("harness-fs-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("cwd");
            Self(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn ctx(dir: &Dir) -> ToolContext<'_> {
        ToolContext::new(&dir.0, 10_000)
    }

    #[test]
    fn read_file_numérote_les_lignes_et_annonce_le_reste() {
        let dir = Dir::new("read");
        fs::write(dir.0.join("a.txt"), "un\ndeux\ntrois\nquatre").expect("fixture");
        let out = ReadFile.run(&json!({"path": "a.txt", "limit": 2}), &ctx(&dir));
        assert!(!out.is_error);
        assert!(out.content.contains("1| un"), "{}", out.content);
        assert!(out.content.contains("2| deux"));
        assert!(!out.content.contains("3| trois"));
        assert!(
            out.content.contains("2 lignes restantes"),
            "{}",
            out.content
        );
        assert!(out.content.contains("offset=2"));
    }

    #[test]
    fn write_file_ne_reecrit_pas_un_contenu_identique() {
        let dir = Dir::new("write");
        let c = ctx(&dir);
        let first = WriteFile.run(&json!({"path": "sub/x.txt", "content": "hello"}), &c);
        assert!(!first.is_error, "{}", first.content);
        assert_eq!(
            fs::read_to_string(dir.0.join("sub/x.txt")).expect("fichier"),
            "hello"
        );
        let mtime = fs::metadata(dir.0.join("sub/x.txt"))
            .expect("meta")
            .modified()
            .expect("mtime");
        let second = WriteFile.run(&json!({"path": "sub/x.txt", "content": "hello"}), &c);
        assert!(second.content.contains("inchange"), "{}", second.content);
        let after = fs::metadata(dir.0.join("sub/x.txt"))
            .expect("meta")
            .modified()
            .expect("mtime");
        assert_eq!(mtime, after, "aucune ecriture disque quand rien ne change");
    }

    #[test]
    fn edit_file_refuse_zero_et_deux_occurrences_sans_replace_all() {
        let dir = Dir::new("edit");
        fs::write(dir.0.join("b.txt"), "alpha\nbeta\nalpha\n").expect("fixture");
        let c = ctx(&dir);
        let zero = EditFile.run(
            &json!({"path": "b.txt", "old_string": "zzz", "new_string": "y"}),
            &c,
        );
        assert!(zero.is_error);
        assert!(zero.content.contains("introuvable"));

        let twice = EditFile.run(
            &json!({"path": "b.txt", "old_string": "alpha", "new_string": "omega"}),
            &c,
        );
        assert!(twice.is_error);
        assert!(
            twice.content.contains("apparait 2 fois"),
            "{}",
            twice.content
        );

        let all = EditFile.run(
            &json!({"path": "b.txt", "old_string": "alpha", "new_string": "omega", "replace_all": true}),
            &c,
        );
        assert!(!all.is_error, "{}", all.content);
        let content = fs::read_to_string(dir.0.join("b.txt")).expect("fichier");
        assert_eq!(content.matches("omega").count(), 2);
        assert!(!content.contains("alpha"));
    }

    #[test]
    fn list_dir_trie_les_repertoires_d_abord_et_ignore_le_bruit() {
        let dir = Dir::new("list");
        fs::create_dir_all(dir.0.join("zeta")).expect("dir");
        fs::create_dir_all(dir.0.join("node_modules/pkg")).expect("dir");
        fs::write(dir.0.join("a.txt"), "x").expect("file");
        let out = ListDir.run(&json!({"path": ".", "depth": 1}), &ctx(&dir));
        let lines: Vec<&str> = out.content.lines().collect();
        assert!(lines[1].contains("zeta/"), "{}", out.content);
        assert!(lines[2].contains("a.txt"), "{}", out.content);
        assert!(!out.content.contains("node_modules"), "{}", out.content);
    }

    #[test]
    fn delete_file_refuse_un_repertoire() {
        let dir = Dir::new("del");
        fs::create_dir_all(dir.0.join("sous")).expect("dir");
        let out = DeleteFile.run(&json!({"path": "sous"}), &ctx(&dir));
        assert!(out.is_error);
        assert!(dir.0.join("sous").exists());
    }
}
