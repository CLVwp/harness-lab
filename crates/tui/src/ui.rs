//! Le rendu. Quatre zones : transcript, palette de completion, ligne de saisie,
//! barre d'etat.
//!
//! Aucun calcul de largeur ici : le transcript s'est deja recoupe a la bonne
//! taille, donc `Paragraph` n'a rien a replier — une ligne d'ecran est une
//! ligne de transcript, ce qui rend la selection exacte.

use crate::app::{App, Selection};
use crate::complete::Kind;
use crate::studio::{PAGES, Studio};
use crate::theme::Theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};

fn paint(frame: &mut Frame, area: Rect, bg: Color, theme: &Theme) {
    frame.render_widget(
        Block::default().style(Style::default().bg(bg).fg(theme.ink)),
        area,
    );
}

fn row(area: Rect, y: u16) -> Rect {
    Rect::new(
        area.x,
        area.y.saturating_add(y),
        area.width,
        u16::from(y < area.height),
    )
}

fn inset(mut area: Rect, x: u16, y: u16) -> Rect {
    area.x += x;
    area.y += y;
    area.width = area.width.saturating_sub(2 * x);
    area.height = area.height.saturating_sub(2 * y);
    area
}

fn sidebar(frame: &mut Frame, state: &mut Studio, rail: Rect, project: &str) {
    let theme = state.theme();
    paint(frame, rail, theme.panel, theme);
    let side = inset(rail, 1, 1);
    let height = side.height;
    let tabs = state.project_tabs();
    let tools = height - 11;
    let gap = u16::from(height >= 19);
    let tree_start = 3 + 2 * gap;
    frame.render_widget(Line::styled(" OUTILS", theme.muted), row(side, tools));
    frame.render_widget(
        Line::styled(" CONFIGURATION", theme.muted),
        row(side, height - 4),
    );
    let mut link = |y: u16, label: String, hint: &str, cmd: &str, style: Style| {
        let r = row(side, y);
        let [left, right] =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(7)]).areas(r);
        frame.render_widget(
            Paragraph::new(clip(label, left.width as usize)).style(style),
            left,
        );
        frame.render_widget(Line::styled(format!("{hint:>6}"), theme.muted), right);
        state.hits.push((r, cmd.into()));
    };
    link(
        0,
        format!(" ◈ {project}"),
        "F4 ▾",
        "/project",
        theme.accent.add_modifier(Modifier::BOLD),
    );
    link(
        1 + gap,
        " + Nouvelle session".into(),
        "Ctrl N",
        "/new",
        Style::default().fg(theme.ink),
    );
    let count = tabs
        .iter()
        .filter(|&&i| state.tabs[i].parent.is_none())
        .count();
    link(
        tree_start - 1,
        format!(" SESSIONS · {count}"),
        "F3 ›",
        "/sessions",
        theme.muted,
    );

    // Les réglages restent ancrés en bas. La hauteur supplémentaire revient
    // à l'arbre de la session, y compris sur un terminal très haut.
    for (y, n) in [
        (tools + 1, 4),
        (tools + 2, 10),
        (tools + 3, 5),
        (tools + 4, 6),
        (tools + 5, 7),
        (height - 3, 9),
        (height - 2, 13),
        (height - 1, 8),
    ] {
        let style = if state.menu.as_ref().is_some_and(|m| m.page == n) {
            theme.accent.bg(theme.selected)
        } else {
            Style::default().fg(theme.ink)
        };
        let hint = if n == 13 {
            theme.name.into()
        } else {
            format!("F{}", n + 1)
        };
        link(
            y,
            format!("  {}", PAGES[n]),
            &hint,
            crate::studio::PAGE_COMMANDS[n],
            style,
        );
    }

    let active = &state.tabs[state.active];
    let parent = active.parent.unwrap_or(state.active);
    let capacity = usize::from(tools - tree_start);
    state.tree = Rect::new(side.x, side.y + tree_start, side.width, tools - tree_start);
    let mut rows = Vec::new();
    let mut focus = 0;
    for i in tabs {
        let t = &state.tabs[i];
        if t.parent.is_some_and(|p| p != parent) {
            continue;
        }
        let selected = i == state.active;
        if selected {
            focus = rows.len();
        }
        let mark = if t.app.pending.is_some() {
            '?'
        } else if t.app.busy {
            t.app.spinner()
        } else if t.failed {
            '!'
        } else if selected {
            '▎'
        } else {
            '·'
        };
        let style = if selected {
            theme.accent.bg(theme.selected).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.ink)
        };
        let indent = if t.parent.is_some() { "  " } else { "" };
        rows.push((
            format!(" {indent}{mark} {}", t.title),
            format!("/tabs {}", i + 1),
            style,
        ));
        if i == parent {
            let children = state
                .tabs
                .iter()
                .filter(|child| child.parent == Some(i))
                .count();
            if children > 0 {
                rows.push((
                    format!("   ├ Sous-agents · {children}  F12"),
                    "/subagent".into(),
                    theme.muted,
                ));
            }
        }
        if selected && !t.timeline.is_empty() {
            rows.push((
                format!("   ├ Étapes · {}  Alt ↑↓", t.timeline.len()),
                "/steps".into(),
                theme.muted,
            ));
            let pos = t
                .timeline
                .iter()
                .position(|s| Some(s.raw) == active.app.anchor)
                .unwrap_or(t.timeline.len() - 1);
            let limit = capacity.saturating_sub(3).min(4);
            let first = (pos + 1).saturating_sub(limit);
            for (n, step) in t.timeline.iter().enumerate().skip(first).take(limit) {
                let style = if Some(step.raw) == active.app.anchor || step.mark == '▶' {
                    theme.accent
                } else {
                    theme.muted
                };
                rows.push((
                    format!("     {} {}", step.mark, step.label),
                    format!("/steps {}", n + 1),
                    style,
                ));
            }
        }
    }
    for (name, id) in &state.recent {
        if !state
            .tabs
            .iter()
            .any(|t| t.cfg.cwd == active.cfg.cwd && t.cfg.session.as_ref() == Some(id))
        {
            rows.push((format!(" ◷ {name}"), format!("/resume {id}"), theme.muted));
        }
    }
    state.tree_max = rows.len().saturating_sub(capacity);
    let first = state
        .tree_offset
        .unwrap_or_else(|| focus.saturating_sub(1))
        .min(state.tree_max);
    state.tree_offset = Some(first);
    for (y, (text, cmd, style)) in rows.into_iter().skip(first).take(capacity).enumerate() {
        let r = row(side, tree_start + y as u16);
        frame.render_widget(Paragraph::new(clip(text, r.width as usize)).style(style), r);
        state.hits.push((r, cmd));
    }
}

pub fn studio(frame: &mut Frame, state: &mut Studio) {
    let area = frame.area();
    state.hits.clear();
    let theme = state.theme();
    paint(frame, area, theme.bg, theme);
    let wide = state.sidebar.unwrap_or(area.width >= 92) && area.width >= 64 && area.height >= 20;
    let compact = area.height < 10 || area.width < 36;
    let nav = if wide { 29 } else { 0 };
    let [header, body] = Layout::vertical([
        Constraint::Length(if compact { 0 } else { 1 }),
        Constraint::Min(0),
    ])
    .areas(area);
    let [rail, main] =
        Layout::horizontal([Constraint::Length(nav), Constraint::Min(0)]).areas(body);
    let tab = &state.tabs[state.active];
    let root = &tab.cfg.cwd;
    let project = state
        .workspace
        .projects
        .iter()
        .find(|(_, path)| *path == root)
        .map_or_else(
            || {
                root.file_name()
                    .unwrap_or(root.as_os_str())
                    .to_string_lossy()
                    .to_string()
            },
            |(name, _)| name.clone(),
        );
    if !compact {
        paint(frame, header, theme.field, theme);
        let [toggle, brand, title, mode, menu] = Layout::horizontal([
            Constraint::Length(if area.width >= 64 && area.height >= 20 {
                5
            } else {
                0
            }),
            Constraint::Length(if area.width >= 56 { 13 } else { 0 }),
            Constraint::Min(0),
            Constraint::Length(if area.width >= 72 { 23 } else { 12 }),
            Constraint::Length(14),
        ])
        .areas(header);
        if toggle.width > 0 {
            frame.render_widget(
                Line::styled(
                    if wide { "  ◀  " } else { "  ▶  " },
                    theme.accent.bg(theme.selected),
                ),
                toggle,
            );
            state.hits.push((toggle, "/sidebar".into()));
        }
        frame.render_widget(
            Line::styled("  ◈  harness", theme.accent.add_modifier(Modifier::BOLD)),
            brand,
        );
        frame.render_widget(
            Line::from(vec![
                Span::styled(format!("{project}  /  "), theme.muted),
                Span::raw(&tab.title),
            ]),
            title,
        );
        frame.render_widget(Line::styled("  Ctrl K   ☰ ", theme.accent), menu);
        state.hits.push((menu, "/menu".into()));
        let hint = if mode.width > 12 { "  ⇧ Tab" } else { "" };
        frame.render_widget(
            Line::styled(
                format!("  {}{hint}", tab.cfg.mode.as_str()),
                theme.accent.bg(theme.selected),
            ),
            mode,
        );
        state.hits.push((mode, "/settings".into()));
        state.hits.push((
            title,
            tab.parent
                .map_or_else(|| "/tabs".into(), |p| format!("/tabs {}", p + 1)),
        ));
        state.hits.push((brand, "/project".into()));
    }
    if wide {
        sidebar(frame, state, rail, &project);
    } else {
        state.tree = Rect::default();
    }
    let chat = if compact { main } else { inset(main, 2, 0) };
    state.chat = chat;
    let app = &mut state.tabs[state.active].app;
    let empty = app.transcript.len() == 1 && app.transcript.lines()[0].is_empty() && !app.busy;
    draw_area(frame, app, chat, theme);
    if let Some(p) = &app.palette {
        for offset in 0..p.visible().len() {
            state.hits.push((
                row(chat, (app.viewport + offset) as u16),
                format!("!{}", p.first + offset),
            ));
        }
    }
    if empty && app.viewport >= 9 && chat.width >= 42 {
        let mut welcome = chat;
        welcome.width = chat.width.min(60);
        welcome.x += (chat.width - welcome.width) / 2;
        welcome.y += (app.viewport as u16 - 9) / 2;
        welcome.height = 9;
        frame.render_widget(
            Line::styled(
                "◈  Nouvelle conversation",
                theme.accent.add_modifier(Modifier::BOLD),
            ),
            row(welcome, 0),
        );
        frame.render_widget(
            Line::styled(format!("Dans {project}"), theme.muted),
            row(welcome, 1),
        );
        for (i, (label, hint, cmd)) in [
            ("Reprendre une session", "F3", "/sessions"),
            ("Parcourir les artefacts", "F5", "/artifact"),
            ("Exécuter un workflow", "F6", "/workflow"),
            ("Configurer un bot", "F8", "/bot"),
        ]
        .into_iter()
        .enumerate()
        {
            let r = row(welcome, 3 + i as u16);
            frame.render_widget(
                Line::from(vec![
                    Span::styled("  ›  ", theme.accent),
                    Span::raw(format!("{label:<29}")),
                    Span::styled(hint, theme.muted),
                ]),
                r,
            );
            state.hits.push((r, cmd.into()));
        }
        frame.render_widget(
            Line::styled("  / Commandes    @ Fichiers    Ctrl K Menu", theme.muted),
            row(welcome, 8),
        );
    }
    if let Some((cfg, key)) = &state.connection {
        state.hits.clear();
        let w = main.width.min(72);
        let h = main.height.min(7);
        let panel = Rect::new(
            main.x + (main.width - w) / 2,
            main.y + (main.height - h) / 2,
            w,
            h,
        );
        frame.render_widget(Clear, panel);
        let url = cfg
            .provider
            .base_url
            .as_deref()
            .unwrap_or(cfg.provider.id.default_base_url());
        let text = format!(
            " {url}\n\n Clé API  {}\n\n Entrée · connecter et lister les modèles    Échap · annuler",
            "•".repeat(key.len().min(36))
        );
        frame.render_widget(
            Paragraph::new(text)
                .style(Style::default().bg(theme.panel).fg(theme.ink))
                .block(
                    Block::bordered()
                        .border_type(BorderType::Rounded)
                        .border_style(theme.accent)
                        .title(format!(" {} · clé en mémoire ", cfg.provider.id.as_str())),
                ),
            panel,
        );
    } else if let Some(menu) = &state.menu {
        let width = main.width.min(76);
        let height = main.height.min(18);
        if width < 8 || height < 5 {
            return;
        }
        let panel = Rect::new(
            main.x + (main.width - width) / 2,
            main.y + (main.height - height) / 2,
            width,
            height,
        );
        state.hits.retain(|(rect, _)| !panel.intersects(*rect));
        frame.render_widget(Clear, panel);
        paint(frame, panel, theme.panel, theme);
        frame.render_widget(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(theme.accent)
                .title(format!(
                    "  {}   {}/{}  ",
                    PAGES[menu.page],
                    menu.page + 1,
                    PAGES.len()
                )),
            panel,
        );
        let inside = inset(panel, 2, 1);
        let search = row(inside, 0);
        frame.render_widget(
            Paragraph::new(format!("  /  {}", menu.query)).style(Style::default().bg(theme.field)),
            search,
        );
        let col = u16::try_from(5 + menu.query.chars().count())
            .unwrap_or(u16::MAX)
            .min(search.width.saturating_sub(1));
        frame.set_cursor_position(Position::new(search.x + col, search.y));
        let count = menu.filtered().count();
        let capacity = inside.height.saturating_sub(3) as usize;
        let start = (menu.selected + 1).saturating_sub(capacity);
        if count == 0 {
            frame.render_widget(
                Line::styled("  Aucun résultat", theme.muted),
                row(inside, 2),
            );
        }
        for (pos, (idx, item)) in menu
            .filtered()
            .enumerate()
            .skip(start)
            .take(capacity)
            .enumerate()
        {
            let r = row(inside, 2 + pos as u16);
            let active = idx == menu.selected;
            if active {
                paint(frame, r, theme.selected, theme);
            }
            let session =
                item.command.starts_with("/resume ") || item.command.starts_with("restore ");
            let actions = if session && r.width >= 38 {
                15
            } else if menu.page == 13 && r.width >= 38 {
                9
            } else {
                0
            };
            let [name, detail, buttons] = Layout::horizontal([
                Constraint::Percentage(44),
                Constraint::Fill(1),
                Constraint::Length(actions),
            ])
            .areas(r);
            frame.render_widget(
                Line::styled(
                    clip(
                        format!(" {} {}", if active { "›" } else { " " }, item.label),
                        name.width as usize,
                    ),
                    if active {
                        theme.accent
                    } else {
                        Style::default()
                    },
                ),
                name,
            );
            frame.render_widget(
                Line::styled(
                    clip(item.detail.clone(), detail.width as usize),
                    theme.muted,
                ),
                detail,
            );
            state.hits.push((r, format!("#{idx}")));
            if menu.page == 13
                && actions > 0
                && let Some(palette) = Theme::find(&item.label)
            {
                frame.render_widget(
                    Line::from(vec![
                        Span::styled("   ", Style::default().bg(palette.bg)),
                        Span::styled(" Aa", palette.accent.bg(palette.panel)),
                        Span::styled(" +", Style::default().fg(palette.added).bg(palette.field)),
                        Span::styled("-", Style::default().fg(palette.removed).bg(palette.field)),
                    ]),
                    buttons,
                );
            } else if session && actions > 0 {
                let [archive, delete] =
                    Layout::horizontal([Constraint::Length(11), Constraint::Length(4)])
                        .areas(buttons);
                frame.render_widget(
                    Line::styled(
                        if menu.page == 14 {
                            " Restaurer"
                        } else {
                            " Archiver"
                        },
                        theme.accent,
                    ),
                    archive,
                );
                frame.render_widget(
                    Line::styled(" × ", Style::default().fg(theme.removed)),
                    delete,
                );
                state.hits.push((archive, format!("action:archive:{idx}")));
                state.hits.push((delete, format!("action:delete:{idx}")));
            }
        }
        let hints = match menu.page {
            _ if menu
                .entries
                .iter()
                .any(|e| e.command.starts_with("delete ")) =>
            {
                "Suppression irréversible · Entrée Valider · Esc Annuler"
            }
            2 => "Entrée Ouvrir   Ctrl+A Archiver   Ctrl+D Supprimer   Esc",
            13 => "↑↓ Aperçu   Entrée Appliquer   Esc Annuler",
            14 => "Entrée Restaurer   Ctrl+D Supprimer   Esc",
            15 => "↑↓ Modèle   Entrée Ouvrir   Esc",
            4 => "↔ Pages  Ctrl+U Utiliser  Ctrl+E Modifier  Ctrl+D Retirer  Esc",
            3..=7 | 10 => "↔ Pages  Entrée  Ctrl+E Modifier  Ctrl+D Retirer  Esc",
            _ => "↔ Rubriques   ↑↓ Choisir   Entrée   Esc",
        };
        frame.render_widget(
            Line::styled(format!(" {hints}  ·  {count}"), theme.muted),
            row(inside, inside.height - 1),
        );
    }
}

#[cfg(test)]
pub fn draw(frame: &mut Frame, app: &mut App) {
    draw_area(frame, app, frame.area(), &crate::theme::THEMES[0]);
}

fn draw_area(frame: &mut Frame, app: &mut App, area: Rect, theme: &Theme) {
    if area.is_empty() {
        return;
    }
    // La hauteur de la barre d'etat s'adapte : une question d'approbation peut
    // etre longue, et la couper serait le pire moment.
    let status_height = app.pending.as_ref().map_or(1, |q| {
        ((q.chars().count() + 2).div_ceil(area.width as usize) as u16 + 1)
            .min(area.height.saturating_sub(2))
            .max(1)
    });
    let roomy = area.height >= 12 && area.width >= 48;
    let input_height = if roomy { 3 } else { 1 };
    // La palette prend la hauteur de ce qu'elle propose, et rien du tout quand
    // il n'y a rien a proposer : le transcript reprend la place.
    let palette_height = app
        .palette
        .as_ref()
        .map_or(0, |p| p.window() as u16)
        .min(area.height.saturating_sub(input_height + status_height + 1));
    let chunks = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(palette_height),
        Constraint::Length(input_height),
        Constraint::Length(status_height),
    ])
    .split(area);
    app.viewport = chunks[0].height as usize;

    // --- Transcript, ancre en bas, `scroll` remonte dans le passe.
    let width = chunks[0].width as usize;
    if width > 0 {
        app.set_width(width);
    }
    let start = app.view_start();
    let lines: Vec<Line> = app
        .transcript
        .lines()
        .iter()
        .enumerate()
        .skip(start)
        .take(app.viewport)
        .map(|(row, text)| line_for(app, row, text, theme))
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
                    line.style(Style::default().bg(theme.selected))
                } else if palette.kind == Kind::File {
                    line.style(theme.muted)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(
            Paragraph::new(rows).style(Style::default().bg(theme.panel)),
            chunks[1],
        );
    }

    // --- Ligne de saisie. Deux colonnes sont prises par le chevron : c'est la
    // place qui reste pour le texte, et c'est elle qui decide du defilement
    // horizontal. Pendant une approbation elle n'accepte rien : elle annonce
    // les touches, et la question vit dans la barre d'etat. La peindre aux deux
    // endroits doublait le texte le plus long de l'ecran, justement celui qu'on
    // doit lire avant d'autoriser un outil.
    paint(frame, chunks[2], theme.field, theme);
    let input = if roomy {
        frame.render_widget(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(if app.busy { theme.accent } else { theme.muted }),
            chunks[2],
        );
        inset(chunks[2], 2, 1)
    } else {
        chunks[2]
    };
    let (visible, offset) = app.input_window((input.width as usize).saturating_sub(2));
    match &app.pending {
        Some(_) => frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("\u{203A} ", theme.muted),
                Span::styled(
                    "y = autoriser \u{00B7} n = refuser",
                    Style::default().fg(theme.added),
                ),
            ])),
            input,
        ),
        None => {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("\u{203A} ", theme.accent),
                    if visible.is_empty() && roomy {
                        Span::styled("Votre message…    / commandes    @ fichiers", theme.muted)
                    } else {
                        Span::raw(visible)
                    },
                ])),
                input,
            );
            // Le curseur suit la saisie. Pendant une approbation il n'y a rien
            // a taper : pas de caret, sinon il clignote sur une invite qui ne
            // prend pas de texte.
            let col = input
                .x
                .saturating_add(2)
                .saturating_add(u16::try_from(app.cursor - offset).unwrap_or(u16::MAX))
                .min(input.right().saturating_sub(1));
            if !input.is_empty() {
                frame.set_cursor_position(Position::new(col, input.y));
            }
        }
    }

    // --- Barre d'etat. Pendant une approbation elle prend DEUX lignes, et
    // c'est la question qui les occupe : `wrap` la replie au lieu de la couper
    // au bord droit, ou l'utilisateur autoriserait ce qu'il ne voit pas.
    let mut segments: Vec<Span> = vec![Span::styled(app.status.clone(), theme.accent)];
    // Le separateur appartient au segment SUIVANT : sans lui, `tok` et
    // l'animation se collent (`~1234/30000 tok· 1.2 s`).
    let sep = || Span::styled(" \u{00B7} ", theme.muted);
    if app.scroll > 0 {
        segments.push(sep());
        segments.push(Span::styled(
            format!("\u{2191} {}", app.scroll),
            theme.muted,
        ));
    }
    if app.busy {
        // L'attente se voit : une image d'animation et le temps qui court.
        // C'est le seul retour dont on dispose quand le modele reflechit.
        segments.push(sep());
        segments.push(Span::styled(
            format!("{} {}", app.spinner(), human_ms(app.elapsed_ms())),
            theme.accent,
        ));
    } else if let Some(ms) = app.elapsed_ms() {
        // Tour fini : on garde le total sous les yeux. Il ne disparait qu'au
        // tour suivant, sinon on ne saurait jamais combien de temps a pris la
        // reponse qu'on vient de lire.
        segments.push(sep());
        segments.push(Span::styled(human_ms(Some(ms)), theme.muted));
    }
    if let Some(notice) = app.notice_text() {
        segments.push(sep());
        segments.push(Span::styled(notice.to_string(), theme.accent));
    }
    let bar = match &app.pending {
        Some(question) => Paragraph::new(format!("? {question}")),
        None => Paragraph::new(Line::from(shorten(segments, chunks[3].width as usize))),
    };
    frame.render_widget(
        bar.style(Style::default().bg(theme.bg))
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
fn prefix_style(text: &str, theme: &Theme) -> Style {
    if text.starts_with("› ") {
        theme.accent.add_modifier(Modifier::BOLD)
    } else if text.starts_with("  ✗") {
        Style::default().fg(theme.removed)
    } else if text.starts_with("  ✓") || text.starts_with("  ·") {
        theme.muted
    } else if text.starts_with("\u{25B8} ") || text.starts_with("\u{25BE} ") {
        theme.accent
    } else if text.starts_with("--- ") || text.starts_with("+++ ") {
        theme.muted.add_modifier(Modifier::BOLD)
    } else if text.starts_with("@@") {
        Style::default().fg(theme.hunk)
    } else if text.starts_with('+') {
        Style::default().fg(theme.added)
    } else if text.starts_with('-') {
        Style::default().fg(theme.removed)
    } else {
        Style::default()
    }
}

/// Une ligne d'ecran : son style de prefixe ou son rendu Markdown, plus la
/// selection par-dessus. Un fragment surligne l'est au CARACTERE : la selection
/// n'est pas la ligne.
fn line_for(app: &App, row: usize, text: &str, theme: &Theme) -> Line<'static> {
    let spans = if app.transcript.markdown(row) {
        crate::markdown::spans(text, app.transcript.code(row), theme)
    } else {
        vec![Span::styled(text.to_string(), prefix_style(text, theme))]
    };
    match app.selection {
        Some(sel) => Line::from(selected(spans, row, sel)),
        None => Line::from(spans),
    }
}

/// Inverse exactement les caracteres de la selection, en decoupant les spans
/// existants : le style Markdown de la ligne reste, la selection s'ajoute.
fn selected(spans: Vec<Span<'static>>, row: usize, sel: Selection) -> Vec<Span<'static>> {
    let (a, b) = if sel.from <= sel.to {
        (sel.from, sel.to)
    } else {
        (sel.to, sel.from)
    };
    if row < a.0 || row > b.0 {
        return spans;
    }
    let start = if row == a.0 { a.1 } else { 0 };
    let end = if row == b.0 { b.1 + 1 } else { usize::MAX };
    let mut out = Vec::new();
    let mut offset = 0;
    for span in spans {
        let len = span.content.chars().count();
        let from = start.saturating_sub(offset).min(len);
        let to = end.saturating_sub(offset).min(len);
        if from >= to {
            out.push(span);
        } else {
            let chars: Vec<char> = span.content.chars().collect();
            if from > 0 {
                out.push(Span::styled(
                    chars[..from].iter().collect::<String>(),
                    span.style,
                ));
            }
            out.push(Span::styled(
                chars[from..to].iter().collect::<String>(),
                span.style.add_modifier(Modifier::REVERSED),
            ));
            if to < len {
                out.push(Span::styled(
                    chars[to..].iter().collect::<String>(),
                    span.style,
                ));
            }
        }
        offset += len;
    }
    out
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

    #[test]
    fn une_reponse_markdown_garde_son_style_sous_la_selection() {
        let mut app = App::new(60, 4);
        app.push_markdown("du **gras** et `code`\n");
        // « gras » : colonnes 5 a 8, marqueurs compris autour.
        app.selection = Some(Selection {
            from: (0, 5),
            to: (0, 8),
        });
        let mut terminal = Terminal::new(TestBackend::new(60, 4)).expect("terminal de test");
        terminal.draw(|frame| draw(frame, &mut app)).expect("rendu");
        let buffer = terminal.backend().buffer();
        let text: String = (0..24)
            .map(|x| buffer[(x, 0)].symbol().to_string())
            .collect::<String>()
            .trim_end()
            .to_string();
        assert_eq!(text, "du **gras** et `code`", "le texte n'est pas reecrit");
        for x in 5..9 {
            let cell = &buffer[(x, 0)];
            assert!(cell.modifier.contains(Modifier::BOLD), "gras en {x}");
            assert!(
                cell.modifier.contains(Modifier::REVERSED),
                "selection en {x}"
            );
        }
        // Le code inline prend la couleur dediee, sans gras.
        let code = (14..18)
            .find(|x| buffer[(*x, 0)].symbol() == "c")
            .expect("le code est la");
        assert_eq!(buffer[(code, 0)].fg, crate::theme::THEMES[0].hunk);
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
            crate::theme::THEMES[0].removed,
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
