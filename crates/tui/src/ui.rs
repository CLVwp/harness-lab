//! Le rendu. Trois zones fixes : transcript, ligne de saisie, barre d'etat.
//!
//! Aucun calcul de largeur ici : le transcript s'est deja recoupe a la bonne
//! taille, donc `Paragraph` n'a rien a replier — une ligne d'ecran est une
//! ligne de transcript, ce qui rend la selection exacte.

use crate::app::App;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

const ACCENT: Color = Color::Rgb(216, 178, 106);
const MUTED: Color = Color::Rgb(150, 150, 150);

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
    let chunks = Layout::vertical([
        Constraint::Min(1),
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
        .map(|(row, text)| highlight(app, row, text))
        .collect();
    frame.render_widget(Paragraph::new(lines), chunks[0]);

    // --- Ligne de saisie. Deux colonnes sont prises par le chevron : c'est la
    // place qui reste pour le texte, et c'est elle qui decide du defilement
    // horizontal. Pendant une approbation elle n'accepte rien : elle annonce
    // les touches, et la question vit dans la barre d'etat. La peindre aux deux
    // endroits doublait le texte le plus long de l'ecran, justement celui qu'on
    // doit lire avant d'autoriser un outil.
    let (visible, offset) = app.input_window((chunks[1].width as usize).saturating_sub(2));
    match &app.pending {
        Some(_) => frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("\u{203A} ", muted()),
                Span::styled(
                    "y = autoriser \u{00B7} n = refuser",
                    Style::default().fg(Color::Rgb(120, 200, 120)),
                ),
            ])),
            chunks[1],
        ),
        None => {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("\u{203A} ", accent()),
                    Span::raw(visible),
                ])),
                chunks[1],
            );
            // Le curseur suit la saisie. Pendant une approbation il n'y a rien
            // a taper : pas de caret, sinon il clignote sur une invite qui ne
            // prend pas de texte.
            let col = chunks[1]
                .x
                .saturating_add(2)
                .saturating_add(u16::try_from(app.cursor - offset).unwrap_or(u16::MAX))
                .min(chunks[1].right().saturating_sub(1));
            frame.set_cursor_position(Position::new(col, chunks[1].y));
        }
    }

    // --- Barre d'etat. Pendant une approbation elle prend DEUX lignes, et
    // c'est la question qui les occupe : `wrap` la replie au lieu de la couper
    // au bord droit, ou l'utilisateur autoriserait ce qu'il ne voit pas.
    let mut segments: Vec<Span> = vec![Span::styled(app.status.clone(), accent())];
    if app.scroll > 0 {
        segments.push(Span::styled(
            format!("\u{00B7} \u{2191} {}", app.scroll),
            muted(),
        ));
    }
    if app.busy {
        segments.push(Span::styled("\u{00B7} generation\u{2026}", muted()));
    }
    if let Some(notice) = app.notice_text() {
        segments.push(Span::styled(format!("\u{00B7} {notice}"), accent()));
    }
    let status = match &app.pending {
        Some(question) => format!("? {question}"),
        None => segments
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>(),
    };
    frame.render_widget(
        Paragraph::new(status)
            .style(Style::default().bg(Color::Rgb(38, 38, 38)))
            .wrap(Wrap { trim: true }),
        chunks[2],
    );
}

/// Un fragment surligne, au CARACTERE : la selection n'est pas la ligne.
fn highlight(app: &App, row: usize, text: &str) -> Line<'static> {
    let Some(sel) = app.selection else {
        return Line::raw(text.to_string());
    };
    let (a, b) = if sel.from <= sel.to {
        (sel.from, sel.to)
    } else {
        (sel.to, sel.from)
    };
    if row < a.0 || row > b.0 {
        return Line::raw(text.to_string());
    }
    let chars: Vec<char> = text.chars().collect();
    let start = if row == a.0 { a.1.min(chars.len()) } else { 0 };
    let end = if row == b.0 {
        (b.1 + 1).min(chars.len())
    } else {
        chars.len()
    };
    if end <= start {
        return Line::raw(text.to_string());
    }
    Line::from(vec![
        Span::raw(chars[..start].iter().collect::<String>()),
        Span::styled(
            chars[start..end].iter().collect::<String>(),
            Style::default().add_modifier(Modifier::REVERSED),
        ),
        Span::raw(chars[end..].iter().collect::<String>()),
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
}
