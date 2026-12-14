//! La completion de la ligne de saisie : `/` pour les commandes, `@` pour les
//! fichiers du projet.
//!
//! Le modele ne connait ni ratatui ni le terminal : il prend la saisie et le
//! curseur, il rend une palette (ou rien). L'UI la peint, `App` decide de ce
//! qu'une touche fait — c'est ce qui rend les trois testables separement.

use std::path::{Path, PathBuf};

/// Nombre de fichiers indexes au maximum. Un `target/` de 200 000 fichiers ne
/// doit pas se payer a chaque frappe ; au-dela on complete ce qu'on a vu.
const FILE_LIMIT: usize = 4_000;

/// Profondeur maximale du parcours : au-dela, ce n'est plus un projet.
const DEPTH_LIMIT: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `/` : les commandes du harness.
    Slash,
    /// `@` : un fichier du repertoire de travail.
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    pub kind: Kind,
    /// `(texte insere, description)`.
    pub items: Vec<(String, String)>,
    pub selected: usize,
    /// Premier element affiche : la fenetre glisse pour garder la selection
    /// visible, sinon on choisit a l'aveugle au-dela de la huitieme ligne.
    pub first: usize,
    /// Index, dans la saisie, du caractere qui a ouvert la palette (`/` ou `@`).
    pub start: usize,
}

impl Palette {
    /// Hauteur de la fenetre : la palette ne doit pas manger le transcript.
    pub fn window(&self) -> usize {
        self.items.len().min(6)
    }

    /// Entrees visibles, selection comprise.
    pub fn visible(&self) -> &[(String, String)] {
        let end = (self.first + self.window()).min(self.items.len());
        self.items.get(self.first..end).unwrap_or(&[])
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
        if self.selected < self.first {
            self.first = self.selected;
        }
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.items.len() {
            self.selected += 1;
        }
        if self.selected >= self.first + self.window() {
            self.first = self.selected + 1 - self.window();
        }
    }

    /// Le texte a ecrire a la place du fragment tape.
    pub fn accepted(&self) -> Option<&str> {
        self.items.get(self.selected).map(|(text, _)| text.as_str())
    }
}

/// L'index des fichiers, construit une seule fois puis filtre a chaque frappe.
pub struct Completer {
    root: PathBuf,
    files: Option<Vec<String>>,
}

impl Completer {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            files: None,
        }
    }

    /// Palette correspondant a la saisie courante, ou `None` si le curseur
    /// n'est pas dans un mot prefixe de `/` ou `@`.
    pub fn update(
        &mut self,
        input: &[char],
        cursor: usize,
        commands: &[(&str, &str)],
    ) -> Option<Palette> {
        let cursor = cursor.min(input.len());
        let start = input[..cursor]
            .iter()
            .rposition(|c| c.is_whitespace())
            .map_or(0, |i| i + 1);
        // Une commande ne se complete qu'en debut de ligne : `voir /mode` est
        // du texte pour le modele, pas une commande.
        let head = input.get(start)?;
        // Le curseur est-il encore derriere le sigle ? Sinon il n'y a pas de
        // prefixe a filtrer, seulement un `/` ou un `@` qu'on vient de taper.
        if cursor <= start {
            return None;
        }
        let prefix: String = input[start + 1..cursor].iter().collect();
        match head {
            '/' if start == 0 => {
                let mut items: Vec<(String, String)> = commands
                    .iter()
                    .filter(|(usage, _)| {
                        let name = usage.trim_start_matches('/');
                        let name = name.split_whitespace().next().unwrap_or(name);
                        name.starts_with(&prefix)
                    })
                    .map(|(usage, description)| {
                        (
                            usage.split_whitespace().next().unwrap_or(usage).to_string(),
                            (*description).to_string(),
                        )
                    })
                    .collect();
                // Le plus court d'abord : `/mode` avant `/model` pour « /mo ».
                items.sort_by(|a, b| (a.0.len(), &a.0).cmp(&(b.0.len(), &b.0)));
                Some(Palette {
                    kind: Kind::Slash,
                    items,
                    selected: 0,
                    first: 0,
                    start,
                })
            }
            '@' => {
                let needle = prefix.to_lowercase();
                let items: Vec<(String, String)> = self
                    .paths()
                    .iter()
                    .filter(|path| path.to_lowercase().contains(&needle))
                    .take(FILE_LIMIT / 10)
                    .map(|path| (format!("@{path}"), String::new()))
                    .collect();
                Some(Palette {
                    kind: Kind::File,
                    items,
                    selected: 0,
                    first: 0,
                    start,
                })
            }
            _ => None,
        }
    }

    /// Parcours paresseux : `@` coute un `read_dir` recursif la premiere fois,
    /// puis zero. Un projet ou l'on ne cite jamais de fichier ne paie rien.
    fn paths(&mut self) -> &[String] {
        if self.files.is_none() {
            let mut files = Vec::new();
            walk(&self.root, &self.root, 0, &mut files);
            files.sort();
            files.dedup();
            self.files = Some(files);
        }
        self.files.as_deref().unwrap_or_default()
    }
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > DEPTH_LIMIT || out.len() >= FILE_LIMIT {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Les caches et les dossiers caches n'ont rien a faire dans la liste :
        // `SKIP_DIRS` est deja la liste du `list_dir` du harness, on la reutilise
        // au lieu d'en entretenir une deuxieme qui divergerait.
        if name.starts_with('.') || harness::tools::fs::SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            walk(root, &path, depth + 1, out);
        } else if let Some(rel) = path.strip_prefix(root).ok().and_then(|p| p.to_str()) {
            out.push(rel.replace('\\', "/"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CMDS: &[(&str, &str)] = &[
        ("/help", "liste les commandes"),
        ("/mode [m]", "permissions"),
        ("/clear", "vide la conversation"),
    ];

    fn chars(text: &str) -> Vec<char> {
        text.chars().collect()
    }

    fn temp(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("harness-complete-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).expect("dossier");
        std::fs::create_dir_all(dir.join("target")).expect("dossier");
        std::fs::write(dir.join("src/app.rs"), "").expect("fichier");
        std::fs::write(dir.join("main.rs"), "").expect("fichier");
        std::fs::write(dir.join("target/bruit.rs"), "").expect("fichier");
        dir
    }

    #[test]
    fn le_slash_liste_les_commandes_filtrees_par_prefixe() {
        let mut c = Completer::new(".");
        let all = c.update(&chars("/"), 1, CMDS).expect("palette");
        assert_eq!(all.kind, Kind::Slash);
        assert_eq!(all.items.len(), 3);

        let m = c.update(&chars("/m"), 2, CMDS).expect("palette");
        assert_eq!(m.items.len(), 1);
        assert_eq!(m.accepted(), Some("/mode"), "l'argument n'est pas insere");
        assert_eq!(m.start, 0);
    }

    #[test]
    fn une_barre_oblique_au_milieu_de_la_phrase_ne_complete_pas() {
        let mut c = Completer::new(".");
        assert!(
            c.update(&chars("voir /mod"), 9, CMDS).is_none(),
            "seul le debut de ligne est une commande"
        );
    }

    #[test]
    fn l_arobase_propose_les_fichiers_du_projet_sans_les_caches() {
        let dir = temp("scan");
        let mut c = Completer::new(&dir);
        let p = c.update(&chars("@app"), 4, CMDS).expect("palette");
        assert_eq!(p.kind, Kind::File);
        assert_eq!(
            p.items.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(),
            ["@src/app.rs"],
            "target/ n'est pas indexe et le chemin est relatif au projet"
        );
        let all = c.update(&chars("@"), 1, CMDS).expect("palette");
        assert!(
            all.items.iter().all(|(t, _)| !t.contains("target")),
            "les caches sont exclus : {:?}",
            all.items
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn la_fenetre_suit_la_selection() {
        let mut p = Palette {
            kind: Kind::Slash,
            items: (0..10).map(|i| (format!("{i}"), String::new())).collect(),
            selected: 0,
            first: 0,
            start: 0,
        };
        for _ in 0..8 {
            p.down();
        }
        assert_eq!(p.selected, 8);
        assert!(
            p.visible().iter().any(|(text, _)| text == "8"),
            "la selection reste visible"
        );
        p.up();
        assert_eq!(p.selected, 7);
        assert!(p.first <= 7);
    }
}
