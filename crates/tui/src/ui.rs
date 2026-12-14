//! Le rendu. Quatre zones : transcript, palette de completion, ligne de saisie,
//! barre d'etat.
//!
//! Aucun calcul de largeur ici : le transcript s'est deja recoupe a la bonne
//! taille, donc `Paragraph` n'a rien a replier — une ligne d'ecran est une
//! ligne de transcript, ce qui rend la selection exacte.

use crate::app::App;
use crate::complete::Kind;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

const ACCENT: Color = Color::Rgb(216, 178, 106);
const MUTED: Color = Color::Rgb(150, 150, 150);
const ADDED: Color = Color::Rgb(120, 200, 120);
const REMOVED: Color = Color::Rgb(230, 120, 120);
const HUNK: Color = Color::Rgb(120, 170, 220);
const SELECTED: Color = Color::Rgb(58, 58, 58);

fn accent() -> Style {
    Style::default().fg(ACCENT)
}

fn muted() -> Style {
    Style::default().fg(MUTED)
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    // La hauteur de la barre d'etat s'adapte : une question d'approbation peut
    // etre longue, et la couper serait le pire moment.
    let status_height = if app.pending.is_some() { 2 } else { 1 };
    // La palette prend la hauteur de ce qu'elle propose, et rien du tout quand
    // il n'y a rien a proposer : le transcript reprend la place.
    let palette_height = app.palette.as_ref().map_or(0, |p| p.window() as u16);
    let chunks = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(palette_height),
        Constraint::Length(1),
        Constraint::Length(status_height),
    ])
    .split(area);
    app.viewport = chunks[0].height as usize;

    // --- Transcript, ancre en bas, `scroll` remonte dans le passe.
    let start = app.view_start();
    let width = chunks[0].width as usize;
    if width > 0 {
        app.set_width(width);
    }
    let lines: Vec<Line> = app
        .transcript
        .lines()
        .iter()
        .enumerate()
        .skip(start)
        .take(app.viewport)
        .map(|(row, text)| line_for(app, row, text))
        .collect();
    frame.render_widget(Paragraph::new(lines), chunks[0]);

    // --- Palette : ce que `/` et `@` proposent, la selection en surligne.
    if let Some(palette) = &app.palette {
        let rows: Vec<Line> = palette
            .visible()
            .iter()
            .enumerate()
            .map(|(offset, (text, description))| {
                let chosen = palette.first + offset == palette.selected;
                let marker = if chosen { '\u{25B8}' } else { ' ' };
                let mut line = String::from(marker);
                line.push(' ');
                line.push_str(text);
                if !description.is_empty() {
                    line.push_str("  ");
                    line.push_str(description);
                }
                let line = Line::from(clip(line, chunks[1].width as usize));
                if chosen {
                    line.style(Style::default().bg(SELECTED))
                } else if palette.kind == Kind::File {
                    line.style(muted())
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(rows), chunks[1]);
    }

    // --- Ligne de saisie. Deux colonnes sont prises par le chevron : c'est la
    // place qui reste pour le texte, et c'est elle qui decide du defilement
    // horizontal. Pendant une approbation elle n'accepte rien : elle annonce
    // les touches, et la question vit dans la barre d'etat. La peindre aux deux
    // endroits doublait le texte le plus long de l'ecran, justement celui qu'on
    // doit lire avant d'autoriser un outil.
    let (visible, offset) = app.input_window((chunks[2].width as usize).saturating_sub(2));
    match &app.pending {
        Some(_) => frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("\u{203A} ", muted()),
                Span::styled(
                    "y = autoriser \u{00B7} n = refuser",
                    Style::default().fg(Color::Rgb(120, 200, 120)),
                ),
            ])),
            chunks[2],
        ),
        None => {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("\u{203A} ", accent()),
                    Span::raw(visible),
                ])),
                chunks[2],
            );
            // Le curseur suit la saisie. Pendant une approbation il n'y a rien
            // a taper : pas de caret, sinon il clignote sur une invite qui ne
            // prend pas de texte.
            let col = chunks[2]
                .x
                .saturating_add(2)
                .saturating_add(u16::try_from(app.cursor - offset).unwrap_or(u16::MAX))
                .min(chunks[2].right().saturating_sub(1));
            frame.set_cursor_position(Position::new(col, chunks[2].y));
        }
    }

    // --- Barre d'etat. Pendant une approbation elle prend DEUX lignes, et
    // c'est la question qui les occupe : `wrap` la replie au lieu de la couper
    // au bord droit, ou l'utilisateur autoriserait ce qu'il ne voit pas.
    let mut segments: Vec<Span> = vec![Span::styled(app.status.clone(), accent())];
    // Le separateur appartient au segment SUIVANT : sans lui, `tok` et
    // l'animation se collent (`~1234/30000 tok· 1.2 s`).
    let sep = || Span::styled(" \u{00B7} ", muted());
    if app.scroll > 0 {
        segments.push(sep());
        segments.push(Span::styled(format!("\u{2191} {}", app.scroll), muted()));
    }
    if app.busy {
        // L'attente se voit : une image d'animation et le temps qui court.
        // C'est le seul retour dont on dispose quand le modele reflechit.
        segments.push(sep());
        segments.push(Span::styled(
            format!("{} {}", app.spinner(), human_ms(app.elapsed_ms())),
            Style::default().fg(ACCENT),
        ));
    } else if let Some(ms) = app.elapsed_ms() {
        // Tour fini : on garde le total sous les yeux. Il ne disparait qu'au
        // tour suivant, sinon on ne saurait jamais combien de temps a pris la
        // reponse qu'on vient de lire.
        segments.push(sep());
        segments.push(Span::styled(human_ms(Some(ms)), muted()));
    }
    if let Some(notice) = app.notice_text() {
        segments.push(sep());
        segments.push(Span::styled(notice.to_string(), accent()));
    }
    let bar = match &app.pending {
        Some(question) => Paragraph::new(format!("? {question}")),
        None => Paragraph::new(Line::from(shorten(segments, chunks[3].width as usize))),
    };
    frame.render_widget(
        bar.style(Style::default().bg(Color::Rgb(38, 38, 38)))
            .wrap(Wrap { trim: true }),
        chunks[3],
    );
}

/// Ramene la barre a la largeur disponible en rognant le PREMIER segment, par
/// la gauche. Un `Paragraph` qui deborde ne replie pas : il ecrit une deuxieme
/// ligne qui n'existe pas, et les derniers segments — les tokens, le temps —
/// disparaissent sans laisser de trace. On garde donc la fin du premier
/// segment : `…auto · ~1234/30000 tok` apprend plus que `mock/mock-...`.
fn shorten(mut segments: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let total: usize = segments
        .iter()
        .map(|span| span.content.chars().count())
        .sum();
    let Some(head) = segments.first_mut() else {
        return segments;
    };
    let head_len = head.content.chars().count();
    let rest = total - head_len;
    if total <= width || width <= rest {
        return segments;
    }
    // Une place est perdue par le `…`, d'ou le `-1`.
    let keep = width - rest - 1;
    let chars: Vec<char> = head.content.chars().collect();
    let tail: String = chars[chars.len().saturating_sub(keep)..].iter().collect();
    let style = head.style;
    *head = Span::styled(format!("\u{2026}{tail}"), style);
    segments
}

/// Une duree lisible : sous la seconde on garde les millisecondes, au-dela une
/// decimale suffit. `1.4 s` se lit, `1400 ms` se calcule.
fn human_ms(ms: Option<u128>) -> String {
    match ms {
        None => String::new(),
        Some(ms) if ms < 1000 => format!("{ms} ms"),
        Some(ms) => format!("{:.1} s", ms as f64 / 1000.0),
    }
}

/// Coupe a la largeur, en caracteres comptes : un chemin UTF-8 tronque au
/// milieu d'un `e` accentue ferait paniquer un `String::truncate`.
fn clip(text: String, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text.chars().count() <= width {
        return text;
    }
    let mut cut: String = text.chars().take(width.saturating_sub(1)).collect();
    cut.push('\u{2026}');
    cut
}

/// La couleur d'une ligne, deduite de son prefixe. Le transcript est du texte
/// brut ; c'est ici, et nulle part ailleurs, qu'on decide qu'un `+` est un
/// ajout et qu'un `-` est une suppression.
fn prefix_style(text: &str) -> Style {
    if text.starts_with("\u{25B8} ") || text.starts_with("\u{25BE} ") {
        accent()
    } else if text.starts_with("--- ") || text.starts_with("+++ ") {
        muted().add_modifier(Modifier::BOLD)
    } else if text.starts_with("@@") {
        Style::default().fg(HUNK)
    } else if text.starts_with('+') {
        Style::default().fg(ADDED)
    } else if text.starts_with('-') {
        Style::default().fg(REMOVED)
    } else {
        Style::default()
    }
}

/// Une ligne d'ecran : sa couleur de prefixe, plus la selection par-dessus.
/// Un fragment surligne l'est au CARACTERE : la selection n'est pas la ligne.
fn line_for(app: &App, row: usize, text: &str) -> Line<'static> {
    let base = prefix_style(text);
    let chars: Vec<char> = text.chars().collect();
    let Some(sel) = app.selection else {
        return Line::styled(text.to_string(), base);
    };
    let (a, b) = if sel.from <= sel.to {
        (sel.from, sel.to)
    } else {
        (sel.to, sel.from)
    };
    if row < a.0 || row > b.0 {
        return Line::styled(text.to_string(), base);
    }
    let start = if row == a.0 { a.1.min(chars.len()) } else { 0 };
    let end = if row == b.0 {
        (b.1 + 1).min(chars.len())
    } else {
        chars.len()
    };
    if end <= start {
        return Line::styled(text.to_string(), base);
    }
    Line::from(vec![
        Span::styled(chars[..start].iter().collect::<String>(), base),
        Span::styled(
            chars[start..end].iter().collect::<String>(),
            base.add_modifier(Modifier::REVERSED),
        ),
        Span::styled(chars[end..].iter().collect::<String>(), base),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn render(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal =
            Terminal::new(TestBackend::new(width, height)).expect("terminal de test");
        terminal.draw(|frame| draw(frame, app)).expect("rendu");
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn le_cadre_montre_transcript_saisie_et_barre_d_etat() {
        let mut app = App::new(40, 4);
        app.status = "mock/mock-1".into();
        app.push_line("BANNIERE\n");
        app.input = "salut".chars().collect();
        app.cursor = 5;
        let frame = render(&mut app, 40, 6);
        let lines: Vec<&str> = frame.lines().collect();
        assert_eq!(lines.len(), 6);
        assert!(lines[0].contains("BANNIERE"));
        assert!(
            lines[4].contains("\u{203A} salut"),
            "la saisie est juste au-dessus de l'etat : {frame}"
        );
        assert!(
            lines[5].contains("mock/mock-1"),
            "la barre d'etat est la derniere ligne"
        );
        assert_eq!(
            app.viewport, 4,
            "le modele connait la hauteur reelle du transcript"
        );
    }

    #[test]
    fn un_prompt_plus_long_que_l_ecran_defile_a_gauche() {
        let mut app = App::new(8, 4);
        app.input = "0123456789".chars().collect();
        app.cursor = app.input.len();
        let frame = render(&mut app, 8, 4);
        let input = frame.lines().nth(2).unwrap_or("").to_string();
        assert_eq!(
            input, "\u{203A} 56789",
            "la fin de la saisie reste visible, avec le curseur dedans"
        );
    }

    #[test]
    fn la_question_d_approbation_n_est_peinte_qu_une_fois() {
        let mut app = App::new(40, 4);
        app.push_line("BANNIERE\n");
        app.pending = Some("bash rm -rf /tmp/x".into());
        let frame = render(&mut app, 40, 6);
        assert_eq!(
            frame.matches("bash rm -rf /tmp/x").count(),
            1,
            "la question est dans la barre d'etat, et une seule fois :\n{frame}"
        );
        assert!(
            frame.contains("y = autoriser"),
            "les touches sont sur la ligne de saisie :\n{frame}"
        );
    }

    #[test]
    fn la_selection_surligne_seulement_les_caracteres_choisis() {
        let mut app = App::new(40, 4);
        app.push_line("alpha beta gamma\n");
        app.selection = Some(crate::app::Selection {
            from: (0, 6),
            to: (0, 9),
        });
        let mut terminal = Terminal::new(TestBackend::new(40, 4)).expect("terminal de test");
        terminal.draw(|frame| draw(frame, &mut app)).expect("rendu");
        let buffer = terminal.backend().buffer();
        let reversed: String = (0..40)
            .filter(|x| buffer[(*x, 0)].modifier.contains(Modifier::REVERSED))
            .map(|x| buffer[(x, 0)].symbol().to_string())
            .collect();
        assert_eq!(reversed, "beta", "seul le fragment selectionne est inverse");
    }

    fn key(c: char) -> ratatui::crossterm::event::KeyEvent {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState};
        KeyEvent {
            code: KeyCode::Char(c),
            modifiers: ratatui::crossterm::event::KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    #[test]
    fn la_palette_se_peint_au_dessus_de_la_saisie() {
        let mut app = App::new(40, 4);
        app.push_line("BANNIERE\n");
        for c in "/mo".chars() {
            app.on_key(key(c), 4);
        }
        let frame = render(&mut app, 40, 8);
        let lines: Vec<&str> = frame.lines().collect();
        assert!(
            lines.iter().any(|l| l.contains("\u{25B8} /mode")),
            "la commande proposee est visible :\n{frame}"
        );
        let input = lines
            .iter()
            .position(|line| line.contains("\u{203A} /mo"))
            .unwrap_or(usize::MAX);
        assert_eq!(
            input,
            lines.len() - 2,
            "la saisie reste collee a la barre d'etat :\n{frame}"
        );
    }

    #[test]
    fn la_barre_trop_etroite_roigne_le_nom_et_pas_les_nombres() {
        let mut app = App::new(26, 4);
        app.status = "mock/mock-1 \u{00B7} auto \u{00B7} ~1234/30000 tok".into();
        app.set_busy(true);
        let frame = render(&mut app, 26, 6);
        let bar = frame.lines().last().unwrap_or_default().to_string();
        assert!(
            bar.chars().count() <= 26,
            "rien ne deborde sur une ligne invisible : {bar:?}"
        );
        assert!(
            bar.contains("tok"),
            "les tokens survivent au rognage : {bar:?}"
        );
        assert!(
            !bar.contains("mock/mock-1"),
            "c'est le nom du modele qui part, pas le compteur : {bar:?}"
        );
        assert!(
            bar.starts_with('\u{2026}'),
            "et le rognage se voit : {bar:?}"
        );
    }

    #[test]
    fn l_attente_montre_une_animation_et_le_temps() {
        let mut app = App::new(60, 4);
        app.status = "mock/mock-1 \u{00B7} auto \u{00B7} ~12/30000 tok".into();
        app.set_busy(true);
        let frame = render(&mut app, 60, 6);
        assert!(
            frame.contains("~12/30000 tok"),
            "le contexte et son budget restent sous les yeux :\n{frame}"
        );
        assert!(
            frame.contains(&app.spinner().to_string()),
            "l'animation tourne pendant la generation :\n{frame}"
        );
        assert!(frame.contains(" ms"), "et le temps court :\n{frame}");
    }

    #[test]
    fn un_diff_se_lit_en_couleur_et_se_replie() {
        let mut app = App::new(40, 4);
        // Cinq lignes : le bloc arrive OUVERT (au-dela de six, il se replie).
        app.push_diff("--- a/x.rs\n+++ b/x.rs\n@@ -1,1 +1,1 @@\n-vieux\n+neuf");
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).expect("terminal de test");
        terminal.draw(|frame| draw(frame, &mut app)).expect("rendu");
        let buffer = terminal.backend().buffer();
        let row = (0..12)
            .find(|y| {
                (0..40)
                    .map(|x| buffer[(x, *y)].symbol().to_string())
                    .collect::<String>()
                    .contains("-vieux")
            })
            .expect("la ligne supprimee est peinte : un bloc court arrive ouvert");
        let first = (0..40)
            .find(|x| buffer[(*x, row)].symbol() != " ")
            .expect("un caractere");
        assert_eq!(
            buffer[(first, row)].fg,
            REMOVED,
            "une suppression est rouge, pas grise :\n{frame}",
            frame = (0..12)
                .map(|y| (0..40)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}
