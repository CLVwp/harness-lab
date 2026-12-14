//! Le transcript : lignes brutes, recoupees a la largeur, et selection.
//!
//! On recoupe NOUS-MEMES au lieu de laisser `Paragraph` le faire : une fois les
//! lignes recoupees, une ligne d'ecran = un index, donc une selection souris
//! (ligne, colonne) devient une simple soustraction. C'est exactement ce qui
//! manquait cote TS quand la selection tombait sur des lignes logiques.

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

#[derive(Debug, Default)]
pub struct Transcript {
    raw: Vec<String>,
    wrapped: Vec<String>,
    width: usize,
}

impl Transcript {
    pub fn new(width: usize) -> Self {
        let mut t = Self {
            raw: vec![String::new()],
            wrapped: vec![String::new()],
            width: width.max(1),
        };
        t.rewrap();
        t
    }

    /// Ajoute du texte (peut contenir des `\n`) a la fin du transcript.
    pub fn push(&mut self, text: &str) {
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
        let text = clean.as_str();
        let mut start = 0usize;
        for (i, c) in text.char_indices() {
            if c == '\n' {
                let tail = &text[start..i];
                if let Some(last) = self.raw.last_mut() {
                    last.push_str(tail);
                }
                self.raw.push(String::new());
                start = i + 1;
            }
        }
        if let (Some(tail), Some(last)) = (text.get(start..), self.raw.last_mut()) {
            last.push_str(tail);
        }
        self.rewrap();
    }

    pub fn set_width(&mut self, width: usize) {
        let width = width.max(1);
        if width == self.width {
            return;
        }
        self.width = width;
        self.rewrap();
    }

    pub fn lines(&self) -> &[String] {
        &self.wrapped
    }

    pub fn len(&self) -> usize {
        self.wrapped.len()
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

    fn rewrap(&mut self) {
        let mut wrapped = Vec::with_capacity(self.raw.len());
        for line in &self.raw {
            wrap_line(line, self.width, &mut wrapped);
        }
        self.wrapped = wrapped;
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
    let mut pending_space = false;

    for word in text.split(' ') {
        if word.is_empty() {
            pending_space = !current.is_empty();
            continue;
        }
        let word: Vec<char> = word.chars().collect();
        let word_width: usize = word.iter().map(|c| char_width(*c)).sum();
        let space = usize::from(pending_space && used > 0);
        if used > 0 && used + space + word_width > width {
            out.push(std::mem::take(&mut current));
            used = 0;
        }
        if used > 0 {
            current.push(' ');
            used += 1;
        }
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
        pending_space = true;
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
            ["progres 10%progres 90%", "fin[31m rouge"],
            "retour chariot, cloche et ESC jetes ; tabulation posee en colonne"
        );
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
}
