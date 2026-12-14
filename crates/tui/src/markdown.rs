//! Rendu Markdown minimal du transcript, sans dependance.
//!
//! On ne reecrit JAMAIS le texte : seuls les styles changent. Une ligne reste
//! donc exactement ce qu'on selectionne et ce qu'on colle, marqueurs compris ;
//! les marqueurs sont simplement attenues pour que le contenu ressorte.
//! Pas de parseur complet non plus : on eclaire les structures qui valent le
//! coup dans un transcript (titres, listes, citations, code, gras, liens).

use crate::theme::Theme;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

/// Fence d'un bloc de code : trois backticks ou trois tildes, espaces de tete
/// tolerees. L'etat ouvert/ferme appartient au transcript, qui voit les lignes
/// defiler ; ici on ne fait que reconnaitre la ligne.
pub fn is_fence(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

/// Une ligne d'ecran rendue. `code` vient du transcript : la ligne appartient
/// a un bloc de code ouvert (fence comprise).
pub fn spans(text: &str, code: bool, theme: &Theme) -> Vec<Span<'static>> {
    if code {
        let style = if is_fence(text) {
            theme.muted
        } else {
            code_style(theme)
        };
        return vec![Span::styled(text.to_string(), style)];
    }
    let (indent, rest) = split_indent(text);
    let mut out: Vec<Span<'static>> = Vec::new();
    if !indent.is_empty() {
        out.push(Span::raw(indent.to_string()));
    }
    if rest.is_empty() {
        return out;
    }

    // Titre : les dieses restent, attenues, le texte ressort en accent.
    let hashes = rest.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && rest[hashes..].starts_with(' ') {
        out.push(marker("#".repeat(hashes), theme));
        out.push(Span::raw(" "));
        out.extend(inline(&rest[hashes + 1..], heading_style(theme), theme));
        return out;
    }

    // Separateur : `---`, `***`, `___` (espaces tolerees entre les marques).
    if is_rule(rest) {
        out.push(Span::styled(rest.to_string(), theme.muted));
        return out;
    }

    // Citation : chaque `>` reste, le texte passe en italique attenue.
    if rest.starts_with('>') {
        let mut i = 0;
        for c in rest.chars() {
            match c {
                '>' => out.push(marker(">", theme)),
                ' ' => out.push(Span::raw(" ")),
                _ => break,
            }
            i += 1;
        }
        out.extend(inline(&rest[i..], quote_style(theme), theme));
        return out;
    }

    // Liste : la puce ou le numero est accentue, le reste se rend normalement.
    if let Some(len) = list_marker(rest) {
        let marker_text: String = rest.chars().take(len).collect();
        let after = &rest[len..];
        let content = after.trim_start_matches(' ');
        out.push(Span::styled(
            marker_text,
            theme.accent.add_modifier(Modifier::BOLD),
        ));
        out.push(Span::raw(after[..after.len() - content.len()].to_string()));
        if let Some((done, boxed)) = task_box(content) {
            let style = if done {
                Style::default().fg(theme.added)
            } else {
                theme.muted
            };
            out.push(Span::styled(boxed, style));
            let rest = &content[boxed.len()..];
            out.push(Span::raw(
                rest[..rest.len() - rest.trim_start().len()].to_string(),
            ));
            out.extend(inline(rest.trim_start(), Style::default(), theme));
        } else {
            out.extend(inline(content, Style::default(), theme));
        }
        return out;
    }

    // Tableau : les barres verticales s'effacent, les cellules se rendent.
    if rest.starts_with('|') {
        for (i, cell) in rest.split('|').enumerate() {
            if i > 0 {
                out.push(marker("|", theme));
            }
            out.extend(inline(cell, Style::default(), theme));
        }
        return out;
    }

    out.extend(inline(rest, Style::default(), theme));
    out
}

fn split_indent(text: &str) -> (&str, &str) {
    let rest = text.trim_start_matches(' ');
    (&text[..text.len() - rest.len()], rest)
}

fn is_rule(rest: &str) -> bool {
    let marks: String = rest.chars().filter(|c| !c.is_whitespace()).collect();
    let mut chars = marks.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    marks.len() >= 3 && matches!(first, '-' | '*' | '_') && chars.all(|c| c == first)
}

/// Longueur du marqueur de liste en tete (`-`, `*`, `+`, `12.`, `3)`).
fn list_marker(rest: &str) -> Option<usize> {
    let first = rest.chars().next()?;
    if matches!(first, '-' | '*' | '+') {
        return (rest.chars().nth(1) == Some(' ')).then_some(1);
    }
    if first.is_ascii_digit() {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        let dot = rest.chars().nth(digits)?;
        if matches!(dot, '.' | ')') && rest.chars().nth(digits + 1) == Some(' ') {
            return Some(digits + 1);
        }
    }
    None
}

/// Case a cocher d'une tache : `(cochee, "[x]")`.
fn task_box(content: &str) -> Option<(bool, &'static str)> {
    [("[ ]", false), ("[x]", true), ("[X]", true)]
        .into_iter()
        .find(|(mark, _)| content.starts_with(mark))
        .map(|(mark, done)| (done, mark))
}

/// Le texte d'une ligne, style inline compris.
fn inline(text: &str, base: Style, theme: &Theme) -> Vec<Span<'static>> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut buf = String::new();
    // Compteurs plutot que booleens : `**a *b* c**` doit refermer dans l'ordre.
    let mut strong = 0usize;
    let mut em = 0usize;
    let mut strike = 0usize;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // Code inline : un run de backticks, ferme par le meme run.
        if c == '`' {
            let run = run_len(&chars, i, '`');
            if let Some(close) = find_run(&chars, i + run, '`', run) {
                flush(&mut buf, compose(base, strong, em, strike), &mut out);
                out.push(marker("`".repeat(run), theme));
                out.push(Span::styled(
                    chars[i + run..close].iter().collect::<String>(),
                    code_style(theme),
                ));
                out.push(marker("`".repeat(run), theme));
                i = close + run;
                continue;
            }
        }
        // Gras (`**`, `__`) et italique (`*`, `_`) : le meme delimiteur, mais
        // un run de deux ouvre le gras et un seul l'italique.
        if c == '*' || c == '_' {
            let pair = chars.get(i + 1) == Some(&c);
            let len = if pair { 2 } else { 1 };
            let closing = if pair { strong > 0 } else { em > 0 };
            if delimiter_ok(&chars, i, len, c, closing)
                && (closing || has_later(&chars, i + len, c, len))
            {
                flush(&mut buf, compose(base, strong, em, strike), &mut out);
                if pair {
                    if closing { strong -= 1 } else { strong += 1 }
                } else if closing {
                    em -= 1
                } else {
                    em += 1
                }
                out.push(marker(chars[i..i + len].iter().collect::<String>(), theme));
                i += len;
                continue;
            }
        }
        if c == '~' && chars.get(i + 1) == Some(&'~') {
            let closing = strike > 0;
            if delimiter_ok(&chars, i, 2, '~', closing)
                && (closing || has_later(&chars, i + 2, '~', 2))
            {
                flush(&mut buf, compose(base, strong, em, strike), &mut out);
                if closing {
                    strike -= 1
                } else {
                    strike += 1
                }
                out.push(marker("~~", theme));
                i += 2;
                continue;
            }
        }
        // Lien `[libelle](url)` : tout reste, le libelle ressort, l'url recule.
        if c == '['
            && let Some((label_end, url_end)) = find_link(&chars, i)
        {
            flush(&mut buf, compose(base, strong, em, strike), &mut out);
            out.push(marker("[", theme));
            let label: String = chars[i + 1..label_end].iter().collect();
            out.extend(inline(&label, link_style(theme), theme));
            out.push(marker("](", theme));
            out.push(Span::styled(
                chars[label_end + 2..url_end].iter().collect::<String>(),
                theme.muted,
            ));
            out.push(marker(")", theme));
            i = url_end + 1;
            continue;
        }
        buf.push(c);
        i += 1;
    }
    flush(&mut buf, compose(base, strong, em, strike), &mut out);
    out
}

/// Le delimiteur peut-il ouvrir/fermer ici ? Un marqueur colle a un espace est
/// du texte (`2 * 3`), et `_` ne s'active qu'aux bords d'un mot (`snake_case`).
fn delimiter_ok(chars: &[char], at: usize, len: usize, c: char, closing: bool) -> bool {
    let prev = at.checked_sub(1).map(|p| chars[p]);
    let next = chars.get(at + len).copied();
    if closing {
        prev.is_some_and(|p| !p.is_whitespace())
            && (c != '_' || next.is_none_or(|n| !n.is_alphanumeric()))
    } else {
        next.is_some_and(|n| !n.is_whitespace())
            && (c != '_' || prev.is_none_or(|p| !p.is_alphanumeric()))
    }
}

fn has_later(chars: &[char], from: usize, c: char, len: usize) -> bool {
    find_run(chars, from, c, len).is_some()
}

fn run_len(chars: &[char], from: usize, c: char) -> usize {
    chars[from..].iter().take_while(|x| **x == c).count()
}

/// Position d'un run d'au moins `len` fois `c`, a partir de `from`.
fn find_run(chars: &[char], from: usize, c: char, len: usize) -> Option<usize> {
    (from..chars.len()).find(|&i| chars[i] == c && run_len(chars, i, c) >= len)
}

/// `(index du ] , index de la ))` pour `[libelle](url)` ouvert en `open`.
fn find_link(chars: &[char], open: usize) -> Option<(usize, usize)> {
    let label_end =
        (open + 1..chars.len()).find(|&j| chars[j] == ']' && chars.get(j + 1) == Some(&'('))?;
    let start = label_end + 2;
    let end = start
        + chars[start..]
            .iter()
            .position(|c| *c == ')' || c.is_whitespace())?;
    (chars[end] == ')').then_some((label_end, end))
}

fn compose(base: Style, strong: usize, em: usize, strike: usize) -> Style {
    let mut style = base;
    if strong > 0 {
        style = style.add_modifier(Modifier::BOLD);
    }
    if em > 0 {
        style = style.add_modifier(Modifier::ITALIC);
    }
    if strike > 0 {
        style = style.add_modifier(Modifier::CROSSED_OUT);
    }
    style
}

fn flush(buf: &mut String, style: Style, out: &mut Vec<Span<'static>>) {
    if !buf.is_empty() {
        out.push(Span::styled(std::mem::take(buf), style));
    }
}

fn marker(text: impl Into<String>, theme: &Theme) -> Span<'static> {
    Span::styled(text.into(), theme.muted)
}

fn code_style(theme: &Theme) -> Style {
    Style::default().fg(theme.hunk)
}

fn heading_style(theme: &Theme) -> Style {
    theme.accent.add_modifier(Modifier::BOLD)
}

fn quote_style(theme: &Theme) -> Style {
    theme.muted.add_modifier(Modifier::ITALIC)
}

fn link_style(theme: &Theme) -> Style {
    theme.accent.add_modifier(Modifier::UNDERLINED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::THEMES;

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn sample() -> &'static Theme {
        &THEMES[0]
    }

    #[test]
    fn le_texte_n_est_jamais_reecrit() {
        let samples = [
            "# Titre",
            "- puce **gras** et `code`",
            "  > citation *italique*",
            "1. [x] tache [lien](https://exemple.fr)",
            "| a | b |",
            "---",
            "du texte avec 2 * 3 et snake_case",
            "```rust",
        ];
        for s in samples {
            assert_eq!(text(&spans(s, false, sample())), s, "ligne: {s}");
        }
    }

    #[test]
    fn le_gras_le_code_et_l_italique_sont_styles() {
        let spans = spans("a **b** `c` *d*", false, sample());
        let find = |needle: &str| {
            spans
                .iter()
                .find(|s| s.content == needle)
                .unwrap_or_else(|| panic!("span {needle} absent"))
        };
        assert!(find("b").style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(find("c").style.fg, Some(sample().hunk));
        assert!(find("d").style.add_modifier.contains(Modifier::ITALIC));
        // Les marqueurs restent, attenues.
        assert_eq!(find("**").style.fg, Some(THEMES[0].muted.fg.unwrap()));
    }

    #[test]
    fn un_marqueur_isole_reste_du_texte() {
        let spans = spans("2 * 3 et a_b_c", false, sample());
        assert!(
            spans
                .iter()
                .all(|s| !s.style.add_modifier.contains(Modifier::ITALIC)),
            "pas d'italique sans paire"
        );
    }

    #[test]
    fn un_bloc_de_code_est_peint_d_un_seul_tenant() {
        let spans = spans("let x = **1**;", true, sample());
        assert_eq!(spans.len(), 1, "rien ne se parse dans du code");
        assert_eq!(spans[0].content, "let x = **1**;");
    }

    #[test]
    fn une_fence_est_une_fence() {
        assert!(is_fence("```rust"));
        assert!(is_fence("  ~~~"));
        assert!(!is_fence("`code`"));
    }
}
