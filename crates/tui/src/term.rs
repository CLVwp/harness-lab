//! Cycle de vie du terminal : entrer proprement, sortir proprement, meme quand
//! ca se passe mal.
//!
//! Les trois bugs visibles que ce fichier ferme, et ils n'ont rien de cosmetique :
//!
//! - sans `Show` a la sortie, le prompt du shell revient SANS curseur (l'etat
//!   "curseur cache" est un mode du terminal, pas de la TUI : il survit au
//!   `LeaveAlternateScreen`) ;
//! - sans `Clear` ni `ResetColor`, la derniere image reste collee a l'ecran, ou
//!   pire, ses couleurs debordent sur le prompt suivant ;
//! - une panique s'ecrit dans l'ecran alternatif, donc disparait avec lui : on
//!   rend le terminal AVANT d'afficher la trace, sinon l'utilisateur voit un
//!   terminal casse et pas d'explication.
//!
//! `RESTORED` est global parce que le hook de panique et le `Drop` du garde
//! couvrent le meme evenement : le second passage effacerait le message que le
//! premier vient d'ecrire sur l'ecran normal.

use ratatui::crossterm::cursor::{MoveTo, Show};
use ratatui::crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::style::{Attribute, ResetColor, SetAttribute};
use ratatui::crossterm::terminal::{
    Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

static RESTORED: AtomicBool = AtomicBool::new(false);

/// Prend le terminal : ecran alternatif propre, souris, collage, focus.
pub fn enter<W: Write>(out: &mut W) -> io::Result<()> {
    execute!(
        out,
        EnterAlternateScreen,
        Clear(ClearType::All),
        MoveTo(0, 0),
        SetAttribute(Attribute::Reset),
        ResetColor,
        EnableMouseCapture,
        EnableBracketedPaste,
        EnableFocusChange,
    )
}

/// Rend le terminal tel qu'on l'a trouve. Tout est desactive dans l'ordre
/// inverse de l'activation : un mode oublie ici pourrit la session shell.
pub fn leave<W: Write>(out: &mut W) -> io::Result<()> {
    execute!(
        out,
        Show,
        Clear(ClearType::All),
        MoveTo(0, 0),
        SetAttribute(Attribute::Reset),
        ResetColor,
        DisableFocusChange,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
    )
}

/// Rend le terminal a l'utilisateur, une seule fois. Le mode brut part en
/// dernier : les sequences ci-dessus ont besoin que le terminal soit encore a
/// nous.
pub fn restore() {
    if !claim() {
        return;
    }
    let _ = leave(&mut io::stdout());
    let _ = disable_raw_mode();
}

/// Reserve le droit de rendre le terminal. Le hook de panique et le `Drop`
/// arrivent tous les deux ; sans ce verrou, le second effacerait la trace de
/// panique que le premier vient d'ecrire sur l'ecran normal.
fn claim() -> bool {
    !RESTORED.swap(true, Ordering::SeqCst)
}

/// Filet du mode normal : le process meurt ailleurs, le terminal survit.
pub struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        restore();
    }
}

/// A poser AVANT de toucher au terminal.
pub fn hook_panic() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ansi(text: &[u8]) -> String {
        String::from_utf8_lossy(text).into_owned()
    }

    #[test]
    fn le_terminal_n_est_rendu_qu_une_fois() {
        // Panique et sortie normale peuvent tomber ensemble : seul le premier
        // passage a le droit d'ecrire sur l'ecran.
        assert!(claim(), "le premier appel rend le terminal");
        assert!(!claim(), "le second n'ecrit rien");
    }

    /// Le contrat visible : chaque mode active a l'entree est rendu a la
    /// sortie, et la sortie remet le curseur et les couleurs.
    #[test]
    fn entrer_puis_sortir_remet_le_terminal_d_aplomb() {
        let mut out: Vec<u8> = Vec::new();
        enter(&mut out).expect("entree");
        let entered = ansi(&out);
        assert!(
            entered.contains("\u{1b}[?1049h"),
            "ecran alternatif: {entered:?}"
        );
        assert!(
            entered.contains("\u{1b}[2J"),
            "l'ecran est efface a l'entree"
        );
        assert!(
            entered.contains("\u{1b}[?1004h"),
            "le focus doit etre suivi, sinon un alt-tab laisse un ecran sale: {entered:?}"
        );

        out.clear();
        leave(&mut out).expect("sortie");
        let left = ansi(&out);
        assert!(
            left.contains("\u{1b}[?25h"),
            "le curseur doit revenir, sinon le shell est aveugle: {left:?}"
        );
        assert!(left.contains("\u{1b}[2J"), "l'ecran est efface a la sortie");
        assert!(
            left.contains("\u{1b}[0m"),
            "attributs remis a zero: {left:?}"
        );
        // La souris n'est pas ici : sous Windows crossterm repasse par l'API
        // console et n'ecrit aucun octet ANSI. On verifie donc les modes qui
        // passent vraiment par le flux, sinon le test ne prouve rien sur Linux
        // et casse sur Windows.
        for mode in ["?1004l", "?2004l", "?1049l"] {
            assert!(left.contains(mode), "{mode} doit etre desactive: {left:?}");
        }
        // L'ordre compte : on efface l'ECRAN ALTERNATIF avant d'en sortir.
        // L'inverse laverait l'ecran normal de l'utilisateur, qui verrait son
        // historique disparaitre a chaque lancement de l'app.
        let clear = left.find("\u{1b}[2J").expect("clear");
        let leave_screen = left.find("\u{1b}[?1049l").expect("sortie ecran alternatif");
        assert!(
            clear < leave_screen,
            "clear avant de quitter l'ecran: {left:?}"
        );
    }
}
