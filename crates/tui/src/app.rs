//! L'etat de la TUI, sans terminal : tout ce qui decide "ce qui s'affiche" et
//! "ce que fait cette touche". Testable sans pty, comme la version TS — sauf
//! que le decodage des octets n'est plus ici : c'est crossterm qui livre des
//! `KeyEvent`/`MouseEvent` propres, sequences partielles comprises.

use crate::transcript::Transcript;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use std::time::{Duration, Instant};

/// Selection en coordonnees du transcript (ligne recoupee, colonne), inclusifs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub from: (usize, usize),
    pub to: (usize, usize),
}

impl Selection {
    pub fn moved(&self) -> bool {
        self.from != self.to
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Quit,
    Submit(String),
    Copy(String),
    Interrupt,
    /// Reponse a une demande d'approbation d'outil.
    Approve(bool),
}

pub struct App {
    pub transcript: Transcript,
    pub input: Vec<char>,
    pub cursor: usize,
    pub history: Vec<String>,
    history_pos: Option<usize>,
    /// Lignes remontees depuis le bas.
    pub scroll: usize,
    /// Hauteur du transcript, mise a jour a chaque rendu (le modele en a besoin
    /// pour traduire une ligne d'ecran en ligne de transcript).
    pub viewport: usize,
    pub busy: bool,
    pub notice: Option<(String, Instant)>,
    pub selection: Option<Selection>,
    pub status: String,
    /// Question d'approbation en attente : tant qu'elle est la, les touches
    /// repondent oui/non au lieu de remplir la ligne de saisie.
    pub pending: Option<String>,
}

impl App {
    pub fn new(width: usize, viewport: usize) -> Self {
        Self {
            transcript: Transcript::new(width),
            input: Vec::new(),
            cursor: 0,
            history: Vec::new(),
            history_pos: None,
            scroll: 0,
            viewport,
            busy: false,
            notice: None,
            selection: None,
            status: String::from("harness"),
            pending: None,
        }
    }

    pub fn set_notice(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now() + Duration::from_millis(2500)));
    }

    pub fn notice_text(&self) -> Option<&str> {
        match &self.notice {
            Some((text, until)) if Instant::now() < *until => Some(text),
            _ => None,
        }
    }

    /// A appeler a chaque tour de boucle : retire la notice arrivee a echeance
    /// et dit s'il faut repeindre. `notice_text` seul ne suffit pas — il cache
    /// le message, mais l'ecran garde le dernier rendu.
    pub fn tick(&mut self) -> bool {
        match &self.notice {
            Some((_, until)) if Instant::now() >= *until => {
                self.notice = None;
                true
            }
            _ => false,
        }
    }

    /// Fenetre horizontale sur la ligne de saisie : (texte visible, decalage).
    /// Sans elle, un prompt plus long que l'ecran disparait a droite et le
    /// curseur se collait au bord : on tapait dans le vide.
    pub fn input_window(&self, width: usize) -> (String, usize) {
        if width == 0 {
            return (String::new(), self.cursor);
        }
        // Une colonne reste libre pour le curseur : la placer sur la derniere
        // case de la ligne marche, mais il n'y a plus de place pour le
        // caractere qui suit.
        let start = self.cursor.saturating_sub(width - 1);
        (self.input.iter().skip(start).take(width).collect(), start)
    }

    pub fn input_string(&self) -> String {
        self.input.iter().collect()
    }

    /// Index de la premiere ligne du transcript visible.
    pub fn view_start(&self) -> usize {
        let end = self
            .transcript
            .len()
            .saturating_sub(self.scroll.min(self.max_scroll()));
        end.saturating_sub(self.viewport)
    }

    pub fn set_width(&mut self, width: usize) {
        self.transcript.set_width(width);
    }

    pub fn push_line(&mut self, text: &str) {
        self.transcript.push(text);
    }

    /// Colle du texte dans la ligne de saisie. Une ligne de saisie est UNE
    /// ligne : les retours a la ligne du collage deviennent des espaces, sinon
    /// le cadre part en morceaux.
    pub fn paste(&mut self, text: &str) {
        let clean: Vec<char> = text
            .chars()
            .map(|c| {
                if c == '\n' || c == '\r' || c == '\t' {
                    ' '
                } else {
                    c
                }
            })
            .filter(|c| !c.is_control())
            .collect();
        for (offset, c) in clean.iter().enumerate() {
            self.input.insert(self.cursor + offset, *c);
        }
        self.cursor += clean.len();
        self.history_pos = None;
    }

    /// Applique une touche. `rows` = hauteur du transcript (taille de page).
    pub fn on_key(&mut self, key: KeyEvent, rows: usize) -> Action {
        // Une approbation en attente court-circuite tout le reste : sinon on
        // ecrit dans la ligne de saisie en repondant a une question.
        if self.pending.is_some() {
            return match key.code {
                KeyCode::Char('y' | 'o') | KeyCode::Enter => Action::Approve(true),
                KeyCode::Char('n' | 'a') | KeyCode::Esc => Action::Approve(false),
                _ => Action::None,
            };
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('c') if ctrl => {
                if self.busy {
                    Action::Interrupt
                } else {
                    Action::Quit
                }
            }
            KeyCode::Char('q') if ctrl => Action::Quit,
            KeyCode::Char('u') if ctrl => {
                let tail: Vec<char> = self.input[self.cursor..].to_vec();
                self.input = tail;
                self.cursor = 0;
                Action::None
            }
            KeyCode::Char('w') if ctrl => {
                let head: Vec<char> = self.input[..self.cursor].to_vec();
                let cut = head
                    .iter()
                    .rposition(|c| c.is_whitespace())
                    .map_or(0, |i| i + 1);
                self.input.drain(cut..self.cursor);
                self.cursor = cut;
                Action::None
            }
            KeyCode::Char(c) if !ctrl => {
                self.input.insert(self.cursor, c);
                self.cursor += 1;
                self.history_pos = None;
                Action::None
            }
            KeyCode::Backspace if self.cursor > 0 => {
                self.input.remove(self.cursor - 1);
                self.cursor -= 1;
                self.history_pos = None;
                Action::None
            }
            KeyCode::Delete if self.cursor < self.input.len() => {
                self.input.remove(self.cursor);
                Action::None
            }
            KeyCode::Left => {
                self.cursor = self.cursor.saturating_sub(1);
                Action::None
            }
            KeyCode::Right => {
                self.cursor = (self.cursor + 1).min(self.input.len());
                Action::None
            }
            KeyCode::Home => {
                self.cursor = 0;
                Action::None
            }
            KeyCode::End => {
                self.cursor = self.input.len();
                Action::None
            }
            KeyCode::PageUp => {
                self.scroll = (self.scroll + rows.max(1)).min(self.max_scroll());
                Action::None
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_sub(rows.max(1));
                Action::None
            }
            KeyCode::Up => {
                self.history_up();
                Action::None
            }
            KeyCode::Down => {
                self.history_down();
                Action::None
            }
            KeyCode::Enter => {
                let text = self.input_string().trim().to_string();
                self.input.clear();
                self.cursor = 0;
                if text.is_empty() {
                    return Action::None;
                }
                self.history.push(text.clone());
                self.history_pos = None;
                self.scroll = 0;
                Action::Submit(text)
            }
            KeyCode::Esc => {
                self.input.clear();
                self.cursor = 0;
                self.selection = None;
                Action::None
            }
            _ => Action::None,
        }
    }

    pub fn on_mouse(&mut self, mouse: MouseEvent) -> Action {
        let (col, row) = (mouse.column as usize, mouse.row as usize);
        let in_transcript = row < self.viewport;
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.scroll = (self.scroll + 3).min(self.max_scroll());
                Action::None
            }
            MouseEventKind::ScrollDown => {
                self.scroll = self.scroll.saturating_sub(3);
                Action::None
            }
            MouseEventKind::Down(MouseButton::Left) if in_transcript => {
                let point = (self.view_start() + row, col);
                self.selection = Some(Selection {
                    from: point,
                    to: point,
                });
                Action::None
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(mut sel) = self.selection {
                    // Le glisser peut sortir du transcript : on borne.
                    let row = row.min(self.viewport.saturating_sub(1));
                    sel.to = (self.view_start() + row, col);
                    self.selection = Some(sel);
                }
                Action::None
            }
            MouseEventKind::Up(MouseButton::Left) => match self.selection {
                // Un simple clic (ancre = curseur) ne touche pas au presse-papiers.
                Some(sel) if sel.moved() => Action::Copy(self.transcript.slice(sel.from, sel.to)),
                _ => Action::None,
            },
            _ => Action::None,
        }
    }

    pub fn max_scroll(&self) -> usize {
        self.transcript.len().saturating_sub(self.viewport)
    }

    fn history_up(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let pos = match self.history_pos {
            Some(pos) => pos.saturating_sub(1),
            None => self.history.len() - 1,
        };
        self.history_pos = Some(pos);
        self.input = self.history[pos].chars().collect();
        self.cursor = self.input.len();
    }

    fn history_down(&mut self) {
        let Some(pos) = self.history_pos else { return };
        if pos + 1 >= self.history.len() {
            self.history_pos = None;
            self.input.clear();
            self.cursor = 0;
            return;
        }
        self.history_pos = Some(pos + 1);
        self.input = self.history[pos + 1].chars().collect();
        self.cursor = self.input.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::{KeyEventKind, KeyEventState};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn app() -> App {
        let mut app = App::new(40, 10);
        app.push_line("alpha beta gamma\nseconde ligne ici");
        app
    }

    #[test]
    fn la_saisie_et_le_curseur_se_comportent_comme_un_editeur() {
        let mut app = app();
        for c in "hello".chars() {
            app.on_key(key(KeyCode::Char(c)), 10);
        }
        assert_eq!(app.input_string(), "hello");
        app.on_key(key(KeyCode::Left), 10);
        app.on_key(key(KeyCode::Left), 10);
        app.on_key(key(KeyCode::Char('X')), 10);
        assert_eq!(app.input_string(), "helXlo");
        assert_eq!(app.cursor, 4);
        app.on_key(key(KeyCode::Backspace), 10);
        assert_eq!(app.input_string(), "hello");
        // Ctrl+U efface du debut jusqu'au curseur (curseur a 3 ici) : la queue reste.
        app.on_key(ctrl('u'), 10);
        assert_eq!(app.input_string(), "lo");
        assert_eq!(app.cursor, 0);
        app.on_key(key(KeyCode::End), 10);
        app.on_key(ctrl('u'), 10);
        assert_eq!(
            app.input_string(),
            "",
            "curseur en fin de ligne : tout part"
        );
    }

    #[test]
    fn entree_envoie_et_l_historique_se_remonte() {
        let mut app = app();
        for c in "salut".chars() {
            app.on_key(key(KeyCode::Char(c)), 10);
        }
        assert_eq!(
            app.on_key(key(KeyCode::Enter), 10),
            Action::Submit("salut".into())
        );
        assert_eq!(app.input_string(), "");
        app.on_key(key(KeyCode::Up), 10);
        assert_eq!(app.input_string(), "salut");
        app.on_key(key(KeyCode::Down), 10);
        assert_eq!(app.input_string(), "");
    }

    #[test]
    fn la_selection_souris_copie_au_caractere() {
        let mut app = app();
        // clic en (colonne 6, ligne d'ecran 0) puis glisser jusqu'a (colonne 9)
        let mut click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 6,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(app.on_mouse(click), Action::None);
        click.kind = MouseEventKind::Drag(MouseButton::Left);
        click.column = 9;
        app.on_mouse(click);
        click.kind = MouseEventKind::Up(MouseButton::Left);
        assert_eq!(app.on_mouse(click), Action::Copy("beta".into()));

        // Un simple clic ne copie rien (le presse-papiers de l'utilisateur
        // n'est pas ecrase par un clic malheureux).
        click.kind = MouseEventKind::Down(MouseButton::Left);
        click.column = 2;
        app.on_mouse(click);
        click.kind = MouseEventKind::Up(MouseButton::Left);
        assert_eq!(app.on_mouse(click), Action::None);
    }

    #[test]
    fn une_approbation_en_attente_ne_laisse_pas_ecrire_dans_la_saisie() {
        let mut app = app();
        app.pending = Some("bash rm -rf /tmp/x".into());
        // 'y' autorise au lieu de remplir la ligne de saisie.
        assert_eq!(
            app.on_key(key(KeyCode::Char('y')), 10),
            Action::Approve(true),
            "une question posee detourne la frappe"
        );
        assert_eq!(app.input_string(), "");
        assert_eq!(app.on_key(key(KeyCode::Esc), 10), Action::Approve(false));
        // La saisie reprend une fois la question retiree.
        app.pending = None;
        app.on_key(key(KeyCode::Char('y')), 10);
        assert_eq!(app.input_string(), "y");
    }

    #[test]
    fn la_molette_et_pageup_remontent_sans_depasser() {
        let mut app = App::new(20, 4);
        for i in 0..30 {
            app.push_line(&format!("ligne {i}\n"));
        }
        app.on_key(key(KeyCode::PageUp), 4);
        assert_eq!(app.scroll, 4);
        app.on_key(key(KeyCode::PageDown), 4);
        assert_eq!(app.scroll, 0);
        app.on_key(key(KeyCode::PageDown), 4);
        assert_eq!(app.scroll, 0, "on ne descend pas sous le present");
    }

    #[test]
    fn la_saisie_longue_defile_au_lieu_de_disparaitre() {
        let mut app = App::new(20, 4);
        for c in "abcdefghij".chars() {
            app.on_key(key(KeyCode::Char(c)), 4);
        }
        let (visible, offset) = app.input_window(5);
        assert_eq!((visible.as_str(), offset), ("ghij", 6));
        assert!(
            app.cursor - offset < 5,
            "le curseur doit rester dans la fenetre, sinon on tape dans le vide"
        );
        // La fin du texte recule quand on revient au debut.
        app.on_key(key(KeyCode::Home), 4);
        let (visible, offset) = app.input_window(5);
        assert_eq!((visible.as_str(), offset), ("abcde", 0));
    }

    #[test]
    fn la_notice_s_efface_toute_seule_et_demande_un_rendu() {
        let mut app = app();
        app.notice = Some(("copie".into(), Instant::now()));
        assert!(app.notice_text().is_none(), "deja echue");
        assert!(app.tick(), "l'ecran doit etre repeint quand elle expire");
        assert!(app.notice.is_none());
        assert!(!app.tick(), "une seule fois : le second tour est propre");
    }
}
