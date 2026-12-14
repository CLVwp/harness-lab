//! Le transcript : lignes brutes, recoupees a la largeur, et selection.
//!
//! On recoupe NOUS-MEMES au lieu de laisser `Paragraph` le faire : une fois les
//! lignes recoupees, une ligne d'ecran = un index, donc une selection souris
//! (ligne, colonne) devient une simple soustraction. C'est exactement ce qui
//! manquait cote TS quand la selection tombait sur des lignes logiques.
//!
//! Le recoupage est INCREMENTAL, et ca compte : le moteur pousse du texte a
//! chaque rafale recue, donc une poussee est un chemin chaud. Une ligne brute se
//! replie independamment des autres, mais seule la derniere peut encore grandir :
//! on ne replie donc qu'elle et les lignes qui arrivent, jamais le debut deja
//! replie. Tout replier a chaque poussee faisait grandir le cout d'une poussee
//! avec la longueur de la session — 500 ms pour 150 tours, 2 s pour 300.

/// Largeur d'affichage d'un caractere. Approximation volontaire : les
/// caracteres larges (CJK, emoji) comptent pour 2, le reste pour 1.
fn char_width(c: char) -> usize {
    let cp = c as u32;
    let wide = matches!(cp,
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF |
        0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1F64F |
        0x1F900..=0x1F9FF | 0x20000..=0x3FFFD);
    if wide { 2 } else { 1 }
}

/// Au-dela de six lignes, un bloc arrive replie : c'est la taille ou il
/// commence a noyer la reponse qu'on est en train de lire.
const FOLD_AUTO: usize = 6;

/// Un bloc repliable : `from..to` sont des lignes BRUTES, pas des lignes
/// d'ecran. Le corps reste dans `raw` — replier ne detruit rien, ca decide
/// seulement ce que `rewrap` peint.
#[derive(Debug)]
pub struct Fold {
    from: usize,
    to: usize,
    title: String,
    open: bool,
}

impl Fold {
    /// La ligne de resume, cliquable dans les deux sens. La fleche suit l'etat :
    /// c'est le seul retour visuel dont dispose la souris.
    fn summary(&self) -> String {
        let arrow = if self.open { '\u{25BE}' } else { '\u{25B8}' };
        format!(
            "{arrow} {} \u{00B7} {} ligne(s)",
            self.title,
            self.to - self.from
        )
    }
}

#[derive(Debug, Default)]
pub struct Transcript {
    raw: Vec<String>,
    /// Une entree par ligne brute : vient-elle d'une reponse du modele ? Seules
    /// celles-la passent par le rendu Markdown ; un diff ou une sortie d'outil
    /// garde son style de prefixe.
    md: Vec<bool>,
    /// Etat de fence AVANT chaque ligne brute : `true` = on est dans un bloc de
    /// code. L'etat APRES la ligne se deduit de son contenu, donc une ligne qui
    /// grandit n'invalide jamais celles qui la precedent.
    fence: Vec<bool>,
    wrapped: Vec<String>,
    /// `starts[i]` = index, dans `wrapped`, de la premiere ligne d'ecran de la
    /// ligne brute `i`. C'est le seul etat supplementaire dont on a besoin pour
    /// ne replier que la fin : une ligne brute se replie toute seule, donc les
    /// lignes precedentes n'ont pas a etre retouchees.
    starts: Vec<usize>,
    /// Une entree par ligne d'ecran : l'id de la fold dont c'est la ligne de
    /// resume, sinon `None`. C'est ce qui permet au clic de tomber juste sans
    /// remonter du ecran vers le transcript a la main.
    fold_row: Vec<Option<usize>>,
    /// Une entree par ligne d'ecran : Markdown ? bloc de code ? Le repli peut
    /// couper une ligne brute en plusieurs, l'info doit suivre chaque morceau.
    row_md: Vec<bool>,
    row_code: Vec<bool>,
    folds: Vec<Fold>,
    width: usize,
}

impl Transcript {
    pub fn new(width: usize) -> Self {
        let mut t = Self {
            raw: vec![String::new()],
            md: vec![false],
            fence: vec![false],
            wrapped: Vec::new(),
            starts: vec![0],
            fold_row: Vec::new(),
            row_md: Vec::new(),
            row_code: Vec::new(),
            folds: Vec::new(),
            width: width.max(1),
        };
        t.rewrap();
        t
    }

    pub fn clear(&mut self) {
        *self = Self::new(self.width);
    }

    /// Ajoute du texte (peut contenir des `\n`) a la fin du transcript.
    pub fn push(&mut self, text: &str) {
        let first = self.raw.len().saturating_sub(1);
        self.append_raw(text);
        self.refresh_fence(first);
        self.rewrap_from(first);
    }

    /// Ajoute du texte de reponse du modele : ses lignes passent par le rendu
    /// Markdown. Le texte, lui, reste intact — c'est ce qui garde la selection
    /// au caractere et le presse-papiers fideles.
    pub fn push_markdown(&mut self, text: &str) {
        let first = self.raw.len().saturating_sub(1);
        self.append_raw(text);
        if let Some(lines) = self.md.get_mut(first..) {
            lines.fill(true);
        }
        // La derniere ligne brute est celle qu'on est en train d'ecrire : si
        // elle est vide, le prochain message (outil, systeme) lui appartient.
        // La marquer maintenant donnerait le rendu Markdown a une ligne d'outil.
        if self.raw.last().is_some_and(String::is_empty)
            && let Some(last) = self.md.last_mut()
        {
            *last = false;
        }
        self.refresh_fence(first);
        self.rewrap_from(first);
    }

    /// Recalcule l'etat de fence a partir de `from`. Seules les lignes
    /// Markdown comptent : un bloc de code cite dans un diff ou un fichier lu
    /// ne doit pas laisser la fence ouverte pour le reste du transcript.
    fn refresh_fence(&mut self, from: usize) {
        for i in from + 1..self.raw.len() {
            self.fence[i] =
                self.fence[i - 1] ^ (self.md[i - 1] && crate::markdown::is_fence(&self.raw[i - 1]));
        }
    }

    fn append_raw(&mut self, text: &str) {
        // Un caractere de controle qui passe (retour chariot d'un outil, cloche,
        // sequence ANSI en clair) ecrit un symbole invisible dans une cellule :
        // le cadre part en morceaux et la largeur des lignes devient fausse.
        // `\r` est jete, pas converti : c'est ce qui produit les lignes
        // dupliquees quand un outil redessine sa barre de progression.
        let clean: String = text
            .chars()
            .map(|c| if c == '\t' { ' ' } else { c })
            .filter(|c| *c == '\n' || !c.is_control())
            .collect();
        // Seule la ligne en cours change : on la garde pour ne replier qu'elle
        // et les lignes qui arrivent. Replier tout l'historique ici coutait
        // O(lignes du transcript) par poussee, et le moteur pousse a chaque
        // rafale de texte : le total etait en n², la frappe ralentissait au fil
        // de la session.
        let mut parts = clean.split('\n');
        if let Some(head) = parts.next()
            && let Some(last) = self.raw.last_mut()
        {
            last.push_str(head);
        }
        for part in parts {
            self.raw.push(part.to_string());
            self.md.push(false);
            self.fence.push(false);
        }
    }

    pub fn set_width(&mut self, width: usize) {
        let width = width.max(1);
        if width == self.width {
            return;
        }
        self.width = width;
        self.rewrap();
    }

    /// Ajoute un bloc repliable : un titre, puis un corps qui ne s'affiche
    /// qu'une fois le bloc ouvert. Un bloc court (six lignes ou moins) s'ouvre
    /// tout seul : replier trois lignes cache plus qu'il n'economise.
    pub fn push_fold(&mut self, title: impl Into<String>, body: &str) {
        self.push_block(title, body, false);
    }

    pub fn push_read(&mut self, title: String, body: &str) {
        self.push_block(title, if body.is_empty() { "(vide)" } else { body }, true);
    }

    fn push_block(&mut self, title: impl Into<String>, body: &str, collapsed: bool) {
        // Un bloc ne se colle jamais a la fin du paragraphe precedent : sans
        // ligne vide, le resume du diff arriverait au milieu d'une phrase.
        if self.raw.last().is_some_and(|line| !line.is_empty()) {
            self.push("\n");
        }
        let from = self.raw.len() - 1;
        // Ne pas calculer les lignes d'écran d'un fichier encore plié.
        self.append_raw(body);
        // Le bloc doit se refermer sur une ligne vide. `push` ecrit toujours
        // dans la DERNIERE ligne brute : si elle appartient au bloc, le texte
        // qui suit la modification atterrit dans le diff.
        if !self.raw.last().is_some_and(String::is_empty) {
            self.append_raw("\n");
        }
        let to = self.raw.len() - 1;
        self.refresh_fence(from);
        if to > from {
            self.folds.push(Fold {
                from,
                to,
                title: title.into(),
                open: !collapsed && to - from <= FOLD_AUTO,
            });
        }
        self.rewrap_from(from);
    }

    /// Clic sur une ligne de resume : ouvre ou ferme le bloc. `true` si une
    /// ligne de resume etait bien la.
    pub fn toggle_at(&mut self, row: usize) -> bool {
        let Some(id) = self.fold_row.get(row).copied().flatten() else {
            return false;
        };
        if let Some(fold) = self.folds.get_mut(id) {
            fold.open = !fold.open;
        }
        self.rewrap();
        true
    }

    pub fn last_fold(&self, start: usize, height: usize) -> Option<usize> {
        self.fold_row
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .rev()
            .find_map(|(i, id)| id.map(|_| i))
    }

    pub fn lines(&self) -> &[String] {
        &self.wrapped
    }

    /// La ligne d'ecran vient-elle d'une reponse du modele (rendu Markdown) ?
    pub fn markdown(&self, row: usize) -> bool {
        self.row_md.get(row).copied().unwrap_or(false)
    }

    /// La ligne d'ecran appartient-elle a un bloc de code ouvert ?
    pub fn code(&self, row: usize) -> bool {
        self.row_code.get(row).copied().unwrap_or(false)
    }

    pub fn len(&self) -> usize {
        self.wrapped.len()
    }

    // Les repères de workflow restent valides après un repli ou un changement
    // de largeur : seule leur projection à l'écran change.
    pub fn next_raw_line(&self) -> usize {
        self.raw.len()
    }

    pub fn screen_line(&self, raw: usize) -> usize {
        self.starts.get(raw).copied().unwrap_or(self.wrapped.len())
    }

    /// Texte entre deux points de la VUE (ligne recoupee + colonne), inclusifs.
    pub fn slice(&self, from: (usize, usize), to: (usize, usize)) -> String {
        let (a, b) = if from <= to { (from, to) } else { (to, from) };
        let mut out: Vec<String> = Vec::new();
        let last_row = b.0.min(self.wrapped.len().saturating_sub(1));
        for (row, line) in self.wrapped.iter().enumerate().take(last_row + 1).skip(a.0) {
            let chars: Vec<char> = line.chars().collect();
            let start = if row == a.0 { a.1.min(chars.len()) } else { 0 };
            let end = if row == b.0 {
                (b.1 + 1).min(chars.len())
            } else {
                chars.len()
            };
            out.push(
                chars[start..end]
                    .iter()
                    .collect::<String>()
                    .trim_end()
                    .to_string(),
            );
        }
        out.join("\n").trim_end().to_string()
    }

    /// Recoupe tout : seule une nouvelle largeur l'exige.
    fn rewrap(&mut self) {
        self.rewrap_from(0);
    }

    /// Replie les lignes brutes a partir de `from`, en laissant intact le debut
    /// deja replie. `from` doit etre l'indice de la premiere ligne brute dont le
    /// contenu a change — jamais au-dela.
    fn rewrap_from(&mut self, from: usize) {
        let keep = self.starts.get(from).copied().unwrap_or(0);
        self.wrapped.truncate(keep);
        self.fold_row.truncate(keep);
        self.row_md.truncate(keep);
        self.row_code.truncate(keep);
        self.starts.truncate(from);
        // Un bloc replie tient en UNE ligne d'ecran : `starts` doit quand meme
        // garder une entree par ligne brute, sinon les indices glissent et le
        // recoupage incremental repart de travers.
        let mut next_fold = self.folds.partition_point(|fold| fold.to <= from);
        let mut row = from;
        while row < self.raw.len() {
            let fold = self
                .folds
                .get(next_fold)
                .filter(|fold| fold.from == row)
                .map(|fold| (next_fold, fold.summary(), fold.to, fold.open));
            if let Some((id, summary, to, open)) = fold {
                let anchor = self.wrapped.len();
                self.wrapped.push(summary);
                self.fold_row.push(Some(id));
                self.row_md.push(false);
                self.row_code.push(false);
                for raw in row..to.min(self.raw.len()) {
                    if open {
                        self.starts.push(self.wrapped.len());
                        wrap_line(&self.raw[raw], self.width, &mut self.wrapped);
                        self.fold_row.resize(self.wrapped.len(), None);
                        // Le corps d'une fold est du fichier ou du diff : il
                        // garde son style de prefixe, jamais du Markdown.
                        self.row_md.resize(self.wrapped.len(), false);
                        self.row_code.resize(self.wrapped.len(), false);
                    } else {
                        self.starts.push(anchor);
                    }
                }
                row = to;
                next_fold += 1;
                continue;
            }
            self.starts.push(self.wrapped.len());
            wrap_line(&self.raw[row], self.width, &mut self.wrapped);
            self.fold_row.resize(self.wrapped.len(), None);
            let md = self.md.get(row).copied().unwrap_or(false);
            let code = self.fence.get(row).copied().unwrap_or(false)
                || crate::markdown::is_fence(&self.raw[row]);
            self.row_md.resize(self.wrapped.len(), md);
            self.row_code.resize(self.wrapped.len(), code);
            row += 1;
        }
    }
}

/// Decoupe en respectant les mots ; un mot plus long que la ligne est coupe net.
fn wrap_line(text: &str, width: usize, out: &mut Vec<String>) {
    if width == 0 {
        out.push(text.to_string());
        return;
    }
    let mut current = String::new();
    let mut used = 0usize;
    // Les espaces en attente, tels qu'ils sont ecrits. On les GARDE au lieu de
    // les reduire a un seul : le transcript porte du code, des diffs et des
    // sorties d'outil alignees, et c'est ce texte-la qu'on selectionne et
    // colle. Une indentation aplatie sort fausse du presse-papiers.
    let mut gap = String::new();
    let mut first = true;

    for word in text.split(' ') {
        if word.is_empty() {
            gap.push(' ');
            continue;
        }
        // Le separateur consomme par `split` est UN espace : il appartient au
        // mot qui suit, comme les espaces des morceaux vides deja accumules.
        if !first {
            gap.push(' ');
        }
        let word: Vec<char> = word.chars().collect();
        let word_width: usize = word.iter().map(|c| char_width(*c)).sum();
        // L'indentation de tete est gardee ; un repli, lui, perd les espaces
        // qui l'ont cause — sinon la ligne suivante commencerait par le blanc
        // du mot precedent.
        let mut space = if first || used > 0 {
            gap.chars().count()
        } else {
            0
        };
        if used > 0 && used + space + word_width > width {
            out.push(std::mem::take(&mut current));
            used = 0;
            space = 0;
        } else if used == 0 && space + word_width > width {
            // L'indentation ne tient pas dans la ligne : elle cede avant le mot,
            // sinon un fichier indente de 40 colonnes sortirait blanc.
            space = 0;
        }
        if space > 0 {
            current.push_str(&gap);
            used += space;
        }
        first = false;
        gap.clear();
        let mut i = 0;
        while i < word.len() {
            let mut take = 0;
            let mut w = 0;
            while i + take < word.len() && used + w + char_width(word[i + take]) <= width {
                w += char_width(word[i + take]);
                take += 1;
            }
            if take == 0 {
                // Un seul caractere ne tient pas (largeur 1 et caractere large) :
                // on le pose quand meme, sinon on boucle.
                take = 1;
                w = char_width(word[i]);
            }
            current.extend(&word[i..i + take]);
            used += w;
            i += take;
            if i < word.len() {
                out.push(std::mem::take(&mut current));
                used = 0;
            }
        }
    }
    out.push(current);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recoupe_aux_mots_et_coupe_net_un_mot_trop_long() {
        let mut t = Transcript::new(11);
        t.push("alpha beta gamma\nabcdefghijklm");
        assert_eq!(t.lines(), ["alpha beta", "gamma", "abcdefghijk", "lm"]);
    }

    /// Le contrat du repliage incremental : arriver en morceaux doit donner
    /// exactement le meme texte qu'arriver d'un coup. C'est ce qui autorise a ne
    /// replier que la fin (`rewrap_from`) sans toucher au debut.
    #[test]
    fn arriver_en_morceaux_donne_le_meme_texte_qu_arriver_d_un_coup() {
        let texte = "un tour de parole assez long pour tenir sur plusieurs lignes \
                     avec des 日本語 et un mot-extremement-long-qui-depasse-la-largeur\n\
                     puis une seconde ligne, assez courte\n\net une apres la ligne vide";
        let d_un_coup = {
            let mut t = Transcript::new(24);
            t.push(texte);
            t
        };
        // Coupe n'importe ou, y compris au milieu d'un caractere large et sur
        // les sauts de ligne : c'est ce que fait le moteur quand il diffuse.
        let en_morceaux = {
            let mut t = Transcript::new(24);
            let mut start = 0;
            for (i, _) in texte.char_indices().filter(|(i, _)| i % 7 == 0).skip(1) {
                t.push(&texte[start..i]);
                start = i;
            }
            t.push(&texte[start..]);
            t
        };
        assert_eq!(en_morceaux.lines(), d_un_coup.lines());
        assert_eq!(en_morceaux.len(), d_un_coup.len());
        // Et le recoupage reste le meme apres un redimensionnement, qui lui
        // replie tout.
        let mut redimensionne = en_morceaux;
        redimensionne.set_width(24);
        assert_eq!(redimensionne.lines(), d_un_coup.lines());
    }

    #[test]
    fn la_selection_est_au_caractere_et_traverse_les_lignes() {
        let mut t = Transcript::new(80);
        t.push("alpha beta gamma\nseconde ligne ici");
        // de "beta" (col 6) au debut de "seconde"
        assert_eq!(t.slice((0, 6), (0, 9)), "beta");
        assert_eq!(t.slice((0, 11), (1, 6)), "gamma\nseconde");
        // glisser vers la gauche donne le meme texte
        assert_eq!(t.slice((0, 9), (0, 6)), "beta");
        // un point de vue hors du texte se rabat sur la fin de ligne
        assert_eq!(t.slice((0, 11), (1, 999)), "gamma\nseconde ligne ici");
    }

    #[test]
    fn les_caracteres_de_controle_ne_cassent_pas_la_grille() {
        let mut t = Transcript::new(80);
        t.push("progres 10%\rprogres 90%\u{7}\n\tfin\u{1b}[31m rouge");
        assert_eq!(
            t.lines(),
            ["progres 10%progres 90%", " fin[31m rouge"],
            "retour chariot, cloche et ESC jetes ; tabulation posee en UNE colonne, et gardee"
        );
    }

    #[test]
    fn l_indentation_survit_parce_qu_elle_part_au_presse_papiers() {
        let mut t = Transcript::new(40);
        t.push(
            "    fn main() {
        let x = 1;  // deux espaces
  a  b",
        );
        assert_eq!(
            t.lines(),
            [
                "    fn main() {",
                "        let x = 1;  // deux espaces",
                "  a  b"
            ],
            "l'indentation et les espaces doubles sont gardes tels quels"
        );
        // Et la selection rend exactement ce qui est peint.
        assert_eq!(t.slice((1, 0), (1, 15)), "        let x =");
        // Un repli coupe au mot et ne garde pas les espaces du mot precedent.
        let mut court = Transcript::new(10);
        court.push("ab   cdefghij");
        assert_eq!(court.lines(), ["ab", "cdefghij"]);
    }

    #[test]
    fn le_redimensionnement_recoupe_sans_perdre_de_texte() {
        let mut t = Transcript::new(80);
        t.push("une phrase assez longue pour tenir sur une ligne puis deux");
        assert_eq!(t.len(), 1);
        t.set_width(20);
        assert!(t.len() > 1, "recoupee a 20 colonnes");
        assert_eq!(
            t.lines().join(" ").replace("  ", " ").trim(),
            "une phrase assez longue pour tenir sur une ligne puis deux"
        );
    }

    const DIFF: &str = "--- a/src/x.rs
+++ b/src/x.rs
@@ -1,1 +1,1 @@
-vieux
+neuf
-autre
+autre2";

    #[test]
    fn un_bloc_long_arrive_replie_et_le_clic_l_ouvre() {
        let mut t = Transcript::new(40);
        t.push("avant\n");
        t.push_fold("diff src/x.rs", DIFF);
        assert!(
            t.lines()
                .iter()
                .any(|l| l == "\u{25B8} diff src/x.rs \u{00B7} 7 ligne(s)"),
            "le resume annonce la taille : {:?}",
            t.lines()
        );
        assert!(
            !t.lines().iter().any(|l| l == "-vieux"),
            "ferme, le corps n'est pas peint"
        );

        let row = t
            .lines()
            .iter()
            .position(|l| l.starts_with('\u{25B8}'))
            .expect("ligne de resume");
        assert!(t.toggle_at(row), "le clic tombe sur le resume");
        assert!(
            t.lines().iter().any(|l| l == "-vieux"),
            "ouvert, le corps est la : {:?}",
            t.lines()
        );
        let row = t
            .lines()
            .iter()
            .position(|l| l.starts_with('\u{25BE}'))
            .expect("ligne de resume ouverte");
        assert!(t.toggle_at(row));
        assert!(!t.lines().iter().any(|l| l == "-vieux"), "referme");
        // Un clic hors resume ne fait rien : la selection doit rester possible.
        assert!(!t.toggle_at(0));
    }

    #[test]
    fn un_petit_bloc_s_affiche_ouvert_et_le_reste_suit() {
        let mut t = Transcript::new(40);
        t.push_fold("court", "--- a/x\n+++ b/x");
        assert!(
            t.lines().iter().any(|l| l == "+++ b/x"),
            "deux lignes ne meritent pas d'etre cachees"
        );
        // Le texte pousse APRES un bloc ne rentre pas dedans : le bloc est clos.
        t.push("apres\n");
        assert!(t.lines().iter().any(|l| l == "apres"));
        t.set_width(10);
        assert!(
            t.lines()
                .iter()
                .any(|l| l == "apr\u{00E8}s" || l == "apres"),
            "le recoupage a la nouvelle largeur respecte le bloc"
        );
    }

    #[test]
    fn une_fence_suit_les_poussees_incrementales_et_le_recoupage() {
        let mut t = Transcript::new(80);
        t.push("systeme\n");
        t.push_markdown("```rust\nlet a = 1;\n");
        t.push_markdown("```\napres\n");
        // 0 systeme · 1 fence · 2 corps · 3 fence · 4 apres · 5 vide
        assert!(!t.code(0), "hors bloc de code");
        assert!(t.code(1) && t.code(2) && t.code(3), "fence et corps");
        assert!(!t.code(4), "la fence fermante referme le bloc");
        assert!(!t.markdown(0), "une sortie systeme n'est pas du Markdown");
        assert!(t.markdown(4));
        // Le recoupage a une largeur plus etroite garde l'etat de chaque ligne
        // brute, meme quand elle occupe maintenant plusieurs lignes d'ecran.
        t.set_width(5);
        assert!(!t.code(t.screen_line(0)));
        assert!(t.code(t.screen_line(1)));
        assert!(t.code(t.screen_line(3)));
        assert!(!t.code(t.screen_line(4)));
    }

    #[test]
    fn une_ligne_d_outil_apres_une_reponse_n_est_pas_du_markdown() {
        let mut t = Transcript::new(40);
        t.push_markdown("reponse\n");
        t.push("  \u{2713} outil \u{00B7} 3 ms\n");
        assert!(t.markdown(0));
        assert!(
            !t.markdown(1),
            "la ligne d'outil garde son style de prefixe : {:?}",
            t.lines()
        );
    }

    #[test]
    fn une_fence_dans_un_bloc_non_markdown_ne_fuit_pas() {
        let mut t = Transcript::new(40);
        // Un fichier lu qui contient une fence non fermee ne doit pas laisser
        // le reste du transcript en mode code.
        t.push_read("read_file \u{00B7} a.md".into(), "```\ncode\n");
        t.push_markdown("reponse\n");
        let row = t
            .lines()
            .iter()
            .position(|l| l == "reponse")
            .expect("la reponse est visible");
        assert!(!t.code(row), "la fence du fichier ne compte pas");
    }

    #[test]
    fn le_corps_d_une_fold_n_est_jamais_du_markdown() {
        let mut t = Transcript::new(40);
        t.push_markdown("avant\n");
        t.push_read(
            "read_file \u{00B7} a.rs".into(),
            "```\n**pas du gras**\n```",
        );
        let summary = t
            .lines()
            .iter()
            .position(|l| l.starts_with('\u{25B8}'))
            .expect("resume de fold");
        assert!(!t.markdown(summary) && !t.code(summary));
        assert!(t.toggle_at(summary));
        for row in 0..t.len() {
            if t.lines()[row] != "avant" {
                assert!(!t.markdown(row), "ligne {row} : {:?}", t.lines()[row]);
                assert!(!t.code(row), "ligne {row} : {:?}", t.lines()[row]);
            }
        }
    }
}
