//! L'etat de la TUI, sans terminal : tout ce qui decide "ce qui s'affiche" et
//! "ce que fait cette touche". Testable sans pty, comme la version TS — sauf
//! que le decodage des octets n'est plus ici : c'est crossterm qui livre des
//! `KeyEvent`/`MouseEvent` propres, sequences partielles comprises.

use crate::commands;
use crate::complete::{Completer, Palette};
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
    pub anchor: Option<usize>,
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
    /// Completion `/` et `@` : `None` quand la saisie ne ressemble a rien de
    /// completable, ce qui est le cas normal.
    pub palette: Option<Palette>,
    completer: Completer,
    /// Debut du tour en cours, et duree du precedent. Deux nombres, pas un :
    /// pendant la generation on veut le temps qui court, apres on veut le total.
    busy_since: Option<Instant>,
    pub last_ms: Option<u128>,
    /// Derniere image d'animation peinte : sans elle, `tick` ne saurait pas
    /// qu'il faut repeindre pour faire tourner le spinner.
    spinner_frame: Option<usize>,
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
            anchor: None,
            viewport,
            busy: false,
            notice: None,
            selection: None,
            status: String::from("harness"),
            pending: None,
            palette: None,
            completer: Completer::new("."),
            busy_since: None,
            last_ms: None,
            spinner_frame: None,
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
        let mut dirty = match &self.notice {
            Some((_, until)) if Instant::now() >= *until => {
                self.notice = None;
                true
            }
            _ => false,
        };
        // L'animation d'attente n'avance que si on repeint : c'est `tick` qui
        // decide, parce que c'est la boucle d'evenements qui l'appelle. Sans ce
        // drapeau, le spinner resterait sur sa premiere image jusqu'a la
        // prochaine touche — c'est-a-dire jamais pendant qu'on attend.
        if self.busy {
            let frame = self.spinner_frame();
            if self.spinner_frame != Some(frame) {
                self.spinner_frame = Some(frame);
                dirty = true;
            }
        }
        dirty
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
        if let Some(raw) = self.anchor {
            return self.transcript.screen_line(raw);
        }
        let end = self
            .transcript
            .len()
            .saturating_sub(self.scroll.min(self.max_scroll()));
        end.saturating_sub(self.viewport)
    }

    pub fn set_width(&mut self, width: usize) {
        self.transcript.set_width(width);
        if let Some(raw) = self.anchor {
            self.scroll = self
                .max_scroll()
                .saturating_sub(self.transcript.screen_line(raw));
        }
    }

    pub fn push_line(&mut self, text: &str) {
        self.transcript.push(text);
    }

    /// Texte de reponse du modele : meme contrat que `push_line`, mais le
    /// rendu Markdown s'applique. Le texte source reste intact.
    pub fn push_markdown(&mut self, text: &str) {
        self.transcript.push_markdown(text);
    }

    pub fn clear_conversation(&mut self) {
        self.transcript.clear();
        self.anchor = None;
        self.scroll = 0;
        self.selection = None;
        self.history.clear();
        self.history_pos = None;
        self.last_ms = None;
        self.set_notice("conversation videe");
    }

    /// Un diff d'outil arrive comme un BLOC, pas comme une ligne : il se replie
    /// au-dela de six lignes, et son resume dit deja ce qu'il contient
    /// (`+3 -1`), donc on peut le laisser ferme sans perdre l'essentiel.
    pub fn push_diff(&mut self, diff: &str) {
        let path = diff
            .lines()
            .next()
            .unwrap_or("diff")
            .trim_start_matches("--- a/");
        let count = |mark: char| {
            let header = match mark {
                '+' => "+++",
                _ => "---",
            };
            diff.lines()
                .filter(|line| line.starts_with(mark) && !line.starts_with(header))
                .count()
        };
        self.transcript.push_fold(
            format!("diff {path} (+{} \u{2212}{})", count('+'), count('-')),
            diff,
        );
        self.scroll = 0;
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
        let count = clean.len();
        self.input.splice(self.cursor..self.cursor, clean);
        self.cursor += count;
        self.history_pos = None;
        self.refresh_palette();
    }

    /// Racine de la completion `@`. La vraie racine est le `cwd` du harness :
    /// un `@` ne doit proposer que ce que l'agent a le droit de lire.
    pub fn set_root(&mut self, root: std::path::PathBuf) {
        self.completer = Completer::new(root);
    }

    /// Le moteur demarre et arrete les tours : c'est lui qui sait, pas l'UI.
    /// La duree se mesure ici parce que c'est l'ecran qui l'affiche, et qu'un
    /// aller-retour de plus dans le canal pour un chronometre serait du bruit.
    pub fn set_busy(&mut self, busy: bool) {
        if busy == self.busy {
            return;
        }
        self.busy = busy;
        if busy {
            self.busy_since = Some(Instant::now());
        } else {
            self.last_ms = self
                .busy_since
                .take()
                .map(|start| start.elapsed().as_millis());
        }
    }

    /// Image courante de l'animation. Elle ne depend que du temps ecoule : pas
    /// de compteur a faire avancer, donc pas d'etat a synchroniser.
    const SPINNER: [char; 10] = [
        '\u{280B}', '\u{2819}', '\u{2839}', '\u{2838}', '\u{283C}', '\u{2834}', '\u{2826}',
        '\u{2827}', '\u{2807}', '\u{280F}',
    ];

    pub fn spinner(&self) -> char {
        Self::SPINNER[self.spinner_frame() % Self::SPINNER.len()]
    }

    fn spinner_frame(&self) -> usize {
        let ms = self
            .busy_since
            .map_or(0, |start| start.elapsed().as_millis());
        usize::try_from(ms / 100).unwrap_or(0)
    }

    /// Temps affiche dans la barre d'etat : celui du tour en cours, sinon celui
    /// du dernier. En millisecondes, la mise en forme appartient a l'UI.
    pub fn elapsed_ms(&self) -> Option<u128> {
        match self.busy_since {
            Some(start) => Some(start.elapsed().as_millis()),
            None => self.last_ms,
        }
    }

    /// Recalcule la palette a partir de la saisie. Appelee apres CHAQUE
    /// modification du texte : la palette est une fonction de (texte, curseur),
    /// jamais un etat qu'on garde a la main.
    fn refresh_palette(&mut self) {
        self.palette = self
            .completer
            .update(&self.input, self.cursor, &commands::COMMANDS);
    }

    /// La palette ouverte mange les touches de navigation : on choisit une
    /// completion, on ne remonte pas l'historique. `false` = la touche continue
    /// vers l'editeur.
    fn palette_key(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Enter
            && self.palette.as_ref().is_some_and(|p| {
                p.items.is_empty()
                    || (p.kind == crate::complete::Kind::Slash
                        && p.accepted() == Some(self.input_string().as_str()))
            })
        {
            self.palette = None;
            return false;
        }
        let Some(palette) = self.palette.as_mut() else {
            return false;
        };
        match key.code {
            KeyCode::Up => {
                palette.up();
                true
            }
            KeyCode::Down => {
                palette.down();
                true
            }
            KeyCode::Tab | KeyCode::Enter => {
                self.accept_completion();
                true
            }
            KeyCode::Esc => {
                self.palette = None;
                true
            }
            _ => false,
        }
    }

    /// Ecrit la completion choisie a la place du fragment tape.
    pub fn accept_completion(&mut self) {
        let Some(palette) = self.palette.take() else {
            return;
        };
        let Some(text) = palette.accepted().map(str::to_string) else {
            return;
        };
        let start = palette.start.min(self.cursor);
        let width = text.chars().count();
        self.input.splice(start..self.cursor, text.chars());
        self.cursor = start + width;
    }

    /// Applique une touche. `rows` = hauteur du transcript (taille de page).
    pub fn on_key(&mut self, key: KeyEvent, rows: usize) -> Action {
        // Une approbation en attente court-circuite tout le reste : sinon on
        // ecrit dans la ligne de saisie en repondant a une question.
        if self.pending.is_some() {
            return match key.code {
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    Action::Approve(false)
                }
                KeyCode::Char('y' | 'o') | KeyCode::Enter => Action::Approve(true),
                KeyCode::Char('n' | 'a') | KeyCode::Esc => Action::Approve(false),
                _ => Action::None,
            };
        }
        if self.palette_key(key) {
            return Action::None;
        }
        let action = self.edit(key, rows);
        // Une soumission vide la saisie, une edition la change : dans les deux
        // cas la palette doit refleter le nouveau texte.
        self.refresh_palette();
        action
    }

    fn edit(&mut self, key: KeyEvent, rows: usize) -> Action {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('c') if ctrl => {
                if !self.input.is_empty() {
                    self.input.clear();
                    self.cursor = 0;
                    self.history_pos = None;
                    Action::None
                } else if self.busy {
                    Action::Interrupt
                } else {
                    Action::None
                }
            }
            KeyCode::Char('q') if ctrl => Action::Quit,
            KeyCode::Char('o') if ctrl => {
                if let Some(row) = self.transcript.last_fold(self.view_start(), self.viewport) {
                    self.toggle_block(row);
                }
                Action::None
            }
            KeyCode::Char('u') if ctrl => {
                self.input.drain(..self.cursor);
                self.cursor = 0;
                Action::None
            }
            KeyCode::Char('w') if ctrl => {
                let cut = self.input[..self.cursor]
                    .iter()
                    .rposition(|c| c.is_whitespace())
                    .map_or(0, |i| i + 1);
                self.input.drain(cut..self.cursor);
                self.cursor = cut;
                Action::None
            }
            KeyCode::Char(c) if !ctrl || c == '@' => {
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
                self.anchor = None;
                self.scroll = (self.scroll + rows.max(1)).min(self.max_scroll());
                Action::None
            }
            KeyCode::PageDown => {
                self.anchor = None;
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

    fn toggle_block(&mut self, row: usize) -> bool {
        let start = self.view_start();
        if !self.transcript.toggle_at(row) {
            return false;
        }
        self.selection = None;
        self.scroll = self.max_scroll().saturating_sub(start);
        true
    }

    pub fn on_mouse(&mut self, mouse: MouseEvent) -> Action {
        let (col, row) = (mouse.column as usize, mouse.row as usize);
        let in_transcript = row < self.viewport;
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.anchor = None;
                self.scroll = (self.scroll + 3).min(self.max_scroll());
                Action::None
            }
            MouseEventKind::ScrollDown => {
                self.anchor = None;
                self.scroll = self.scroll.saturating_sub(3);
                Action::None
            }
            MouseEventKind::Down(MouseButton::Left) if in_transcript => {
                // Un clic sur la ligne de resume d'un bloc plie/deroule le
                // diff ; ailleurs il commence une selection. C'est le meme
                // geste, c'est la ligne qui decide.
                let start = self.view_start();
                if self.toggle_block(start + row) {
                    return Action::None;
                }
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
    fn folded_reads_keep_their_header_visible_and_preserve_the_stream() {
        let mut a = App::new(50, 4);
        a.push_line("avant");
        a.transcript
            .push_read("read_file · a.rs".into(), "une ligne");
        a.transcript
            .push_read("read_file · b.rs".into(), "1\n2\n3\n4\n5\n6\n7");
        a.push_line("après");
        let folded = a.transcript.lines().to_vec();
        assert_eq!(folded.len(), 4);
        assert!(folded[1].starts_with('▸') && folded[2].starts_with('▸'));
        a.on_key(ctrl('o'), 4);
        assert_eq!(a.view_start(), 0);
        assert_eq!(a.transcript.lines()[3], "1");
        a.on_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 1,
            row: 2,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(a.transcript.lines(), folded);
    }

    #[test]
    fn clear_resets_view_and_input_history() {
        let mut app = app();
        app.history.push("ancien".into());
        app.scroll = 1;
        app.selection = Some(Selection {
            from: (0, 0),
            to: (1, 0),
        });
        app.clear_conversation();
        app.on_key(key(KeyCode::Up), 10);
        assert!(app.input.is_empty());
        assert!(app.selection.is_none());
        assert_eq!(app.scroll, 0);
        app.push_line("nouveau");
        assert_eq!(app.transcript.lines(), &["nouveau"]);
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
        let ctrl_c = KeyEvent {
            code: KeyCode::Char('c'),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        };
        assert_eq!(
            app.on_key(ctrl_c, 10),
            Action::Approve(false),
            "Ctrl+C refuse au lieu d'interrompre un tour deja en attente"
        );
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

    fn typed(app: &mut App, text: &str) {
        for c in text.chars() {
            app.on_key(key(KeyCode::Char(c)), 10);
        }
    }

    #[test]
    fn la_palette_slash_complete_au_clavier_sans_envoyer() {
        let mut app = App::new(40, 10);
        typed(&mut app, "/mo");
        assert!(
            app.palette.is_some(),
            "la palette s'ouvre des le deuxieme caractere"
        );
        assert_eq!(
            app.on_key(key(KeyCode::Enter), 10),
            Action::None,
            "Entree choisit la completion, il n'envoie pas la ligne"
        );
        assert_eq!(app.input_string(), "/mode", "le nom complet est ecrit");
        assert!(
            app.palette.is_none(),
            "la palette se referme apres le choix"
        );
        // Le tour suivant, Entree envoie pour de vrai.
        assert_eq!(
            app.on_key(key(KeyCode::Enter), 10),
            Action::Submit("/mode".into())
        );
    }

    #[test]
    fn les_fleches_choisissent_dans_la_palette_et_echap_la_ferme() {
        let mut app = App::new(40, 10);
        typed(&mut app, "/");
        let first = app.palette.as_ref().map(|p| p.selected);
        app.on_key(key(KeyCode::Down), 10);
        assert_eq!(
            app.palette.as_ref().map(|p| p.selected),
            first.map(|s| s + 1),
            "la fleche descend dans la liste"
        );
        app.on_key(key(KeyCode::Esc), 10);
        assert!(app.palette.is_none(), "Echap ferme la palette");
        assert_eq!(app.input_string(), "/", "et ne touche pas a la saisie");
    }

    #[test]
    fn l_arobase_complete_un_fichier_du_projet() {
        let dir = std::env::temp_dir().join(format!("harness-arobase-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dossier");
        std::fs::write(dir.join("notes.md"), "").expect("fichier");
        let mut app = App::new(40, 10);
        app.set_root(dir.clone());
        typed(&mut app, "lis @not");
        assert_eq!(
            app.palette.as_ref().map(|p| p.items.len()),
            Some(1),
            "un seul fichier correspond"
        );
        app.on_key(key(KeyCode::Tab), 10);
        assert_eq!(app.input_string(), "lis @notes.md");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn un_diff_arrive_replie_et_compte_ses_lignes() {
        let mut app = App::new(40, 10);
        // Neuf lignes : au-dela de six, le bloc se replie tout seul.
        app.push_diff("--- a/x.rs\n+++ b/x.rs\n@@ -1,3 +1,3 @@\n-v1\n+n1\n-v2\n+n2\n-v3\n+n3");
        assert!(
            app.transcript
                .lines()
                .iter()
                .any(|line| line.starts_with("\u{25B8} diff x.rs (+3 \u{2212}3)")),
            "le resume annonce le solde du diff : {:?}",
            app.transcript.lines()
        );
        assert!(
            !app.transcript.lines().iter().any(|line| line == "-v1"),
            "et le corps reste ferme"
        );
    }

    #[test]
    fn un_tour_chronometre_l_attente_et_la_garde() {
        let mut app = App::new(40, 10);
        assert!(
            app.elapsed_ms().is_none(),
            "rien a afficher avant le premier tour"
        );
        app.set_busy(true);
        assert!(
            app.elapsed_ms().is_some(),
            "pendant le tour, le temps court"
        );
        std::thread::sleep(Duration::from_millis(20));
        app.set_busy(false);
        let ms = app.elapsed_ms().expect("le total reste sous les yeux");
        assert!(ms >= 20, "la duree mesures: {ms} ms");
        assert!(!app.busy);
    }
}
