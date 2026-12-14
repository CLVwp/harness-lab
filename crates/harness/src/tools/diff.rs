//! Le diff d'une modification, produit la ou la verite existe : dans l'outil.
//!
//! Pas d'algorithme LCS. `edit_file` connait exactement le fragment remplace et
//! `write_file` ecrit un contenu entier : dans les deux cas on rogne les lignes
//! communes de tete et de queue, et le reste devient du `-`/`+`. Un vrai diff
//! minimal ferait joli sur un fichier reecrit a 90 %, mais il coute un algo
//! quadratique pour un affichage qu'on replie de toute facon au-dela de six
//! lignes.
//!
//! Le format est celui de `patch(1)` : `--- a/`, `+++ b/`, `@@`, puis les
//! lignes. C'est ce qui permet a la TUI de reconnaitre un bloc sans que le
//! harness ait a lui parler un dialecte a lui.

use std::fmt::Write as _;

/// Nombre de lignes gardees par defaut. Au-dela, le modele lit quand meme le
/// fichier avec `read_file` : noyer le contexte dans un diff de 4000 lignes
/// coute plus cher que le service rendu.
pub const CAP: usize = 80;

/// Diff unifie de `old` vers `new`. `path` sert a l'en-tete, `start` est le
/// numero (1-based) de la premiere ligne du fragment dans le fichier.
///
/// Renvoie une chaine vide quand rien ne change : l'appelant garde alors son
/// message d'origine plutot que d'accrocher un bloc vide.
pub fn unified(path: &str, old: &str, new: &str, start: usize, cap: usize) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();

    // Tete commune.
    let mut head = 0;
    while head < a.len() && head < b.len() && a[head] == b[head] {
        head += 1;
    }
    // Queue commune, sans repasser sous la tete.
    let mut tail = 0;
    while tail < a.len() - head
        && tail < b.len() - head
        && a[a.len() - 1 - tail] == b[b.len() - 1 - tail]
    {
        tail += 1;
    }

    let removed = a.get(head..a.len() - tail).unwrap_or_default();
    let added = b.get(head..b.len() - tail).unwrap_or_default();
    if removed.is_empty() && added.is_empty() {
        return String::new();
    }

    let first = start.saturating_add(head).max(1);
    let mut out = String::new();
    let _ = writeln!(out, "--- a/{path}");
    let _ = writeln!(out, "+++ b/{path}");
    let _ = writeln!(
        out,
        "@@ -{first},{} +{first},{} @@",
        removed.len(),
        added.len()
    );

    // Le plafond porte sur les lignes affichees, pas sur le contenu : un diff
    // tronque au milieu d'un `-`/`+` reste lisible, un diff coupe au milieu
    // d'un caractere non.
    let mut budget = cap;
    let mut hidden = 0usize;
    for (index, line) in removed.iter().chain(added.iter()).enumerate() {
        if budget == 0 {
            hidden += 1;
            continue;
        }
        budget -= 1;
        out.push(if index < removed.len() { '-' } else { '+' });
        out.push_str(line);
        out.push('\n');
    }
    if hidden > 0 {
        let _ = writeln!(out, "... {hidden} ligne(s) de plus");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_remplacement_local_ne_montre_que_la_zone_changee() {
        let old = "alpha\nbeta\ngamma\n";
        let new = "alpha\nBETA\ngamma\n";
        let diff = unified("src/x.rs", old, new, 1, CAP);
        assert_eq!(
            diff, "--- a/src/x.rs\n+++ b/src/x.rs\n@@ -2,1 +2,1 @@\n-beta\n+BETA\n",
            "les lignes communes ne sont pas repeintes"
        );
    }

    #[test]
    fn le_numero_de_ligne_suit_le_debut_du_fragment() {
        // Un `edit_file` a la ligne 40 : le diff doit pointer la, pas la ligne 1.
        let diff = unified("a.txt", "x\ny", "x\nz", 40, CAP);
        assert!(diff.contains("@@ -41,1 +41,1 @@"), "{diff}");
    }

    #[test]
    fn un_contenu_identique_ne_produit_rien() {
        assert_eq!(unified("a.txt", "meme\n", "meme\n", 1, CAP), "");
    }

    #[test]
    fn le_plafond_coupe_a_une_ligne_et_le_dit() {
        let old = (0..10)
            .map(|i| format!("vieux {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let new = (0..10)
            .map(|i| format!("neuf {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let diff = unified("gros.txt", &old, &new, 1, 4);
        let lines: Vec<&str> = diff.lines().collect();
        assert_eq!(lines.len(), 3 + 4 + 1, "{diff}");
        assert_eq!(lines.last(), Some(&"... 16 ligne(s) de plus"));
    }
}
