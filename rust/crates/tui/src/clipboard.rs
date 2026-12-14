//! Presse-papiers.
//!
//! Deux voies, parce qu'aucune ne marche partout : OSC 52 (le terminal ecrit
//! dans le presse-papiers : Windows Terminal, WezTerm, kitty, iTerm, VS Code)
//! et l'outil systeme (`clip` sous Windows, `pbcopy` sous macOS) pour les
//! terminaux qui ignorent OSC 52 — conhost, cmd, PowerShell historique.

use std::io::Write;
use std::process::{Command, Stdio};

/// Base64 sans dependance : 20 lignes contre un crate entier.
fn base64(text: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Le terminal sait-il ecrire dans le presse-papiers via OSC 52 ?
fn osc52_supported() -> bool {
    let env = |key: &str| std::env::var(key).ok().filter(|v| !v.is_empty());
    if env("TMUX").is_some() || env("STY").is_some() {
        return true;
    }
    if env("WT_SESSION").is_some() {
        return true;
    }
    if env("TERM_PROGRAM").is_some() {
        return true;
    }
    let term = env("TERM").unwrap_or_default().to_ascii_lowercase();
    if [
        "kitty",
        "wezterm",
        "alacritty",
        "foot",
        "contour",
        "ghostty",
    ]
    .iter()
    .any(|t| term.contains(t))
    {
        return true;
    }
    // conhost afficherait la sequence en clair au lieu de copier.
    cfg!(not(windows))
}

pub fn copy(text: &str) {
    if text.is_empty() {
        return;
    }
    if osc52_supported() {
        let mut out = std::io::stdout();
        let _ = write!(out, "\x1b]52;c;{}\x1b\\", base64(text));
        let _ = out.flush();
    }
    copy_with_system_tool(text);
}

fn copy_with_system_tool(text: &str) {
    let tool = if cfg!(windows) {
        "clip"
    } else if cfg!(target_os = "macos") {
        "pbcopy"
    } else {
        return;
    };
    let Ok(mut child) = Command::new(tool)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return; // outil absent : OSC 52 reste la voie
    };
    if let Some(stdin) = child.stdin.as_mut() {
        let _ = stdin.write_all(text.as_bytes());
    }
    // On ne bloque pas l'UI pour un presse-papiers : le process vit sa vie.
    let _ = child.try_wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_est_correct_sur_les_trois_alignements() {
        assert_eq!(base64(""), "");
        assert_eq!(base64("a"), "YQ==");
        assert_eq!(base64("ab"), "YWI=");
        assert_eq!(base64("abc"), "YWJj");
        // accents et emoji : l'encodage se fait sur les OCTETS, pas les chars
        assert_eq!(base64("é"), "w6k=");
        assert_eq!(base64("😀"), "8J+YgA==");
    }
}
