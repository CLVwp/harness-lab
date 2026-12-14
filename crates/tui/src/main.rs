//! Le cablage : terminal (crossterm), etat (app), rendu (ui), moteur (thread).
//!
//! Ce qui n'est PAS ici, et c'est tout l'interet du portage : le decodage des
//! octets. Plus de parseur de sequences CSI maison, plus de tampon de moitie de
//! sequence a recoller. crossterm livre des `Event` complets — souris SGR, X10,
//! urxvt, clavier, collage — et gere les lectures partielles pour nous.

mod app;
mod cli;
mod clipboard;
mod commands;
mod complete;
mod config;
mod engine;
mod perf;
mod term;
mod transcript;
mod ui;

use app::{Action, App};
use engine::{Engine, Out};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{self, Event, KeyEventKind};
use ratatui::crossterm::terminal::enable_raw_mode;
use std::io;
use std::sync::mpsc::Sender;
use std::time::Duration;

fn main() {
    // Les arguments d'abord : une erreur de frappe doit sortir AVANT de prendre
    // le terminal en otage.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match cli::parse(&args) {
        Ok(cli) => cli,
        Err(error) => {
            eprintln!(
                "{error}

{}",
                cli::HELP
            );
            std::process::exit(2);
        }
    };
    if cli.help {
        println!("{}", cli::HELP);
        return;
    }
    if let Some(prompt) = cli.prompt {
        engine::run_once(&cli.cfg, &prompt);
        return;
    }
    if let Err(error) = run_tui(cli.cfg) {
        // Sans console (stdout redirige, CI, pipe), crossterm ne peut pas
        // passer en mode brut. Le dire clairement vaut mieux qu'un
        // `Error: os error 1` et un terminal a moitie pris.
        eprintln!("harness: la TUI a besoin d'un terminal interactif ({error})");
        eprintln!("sans terminal : harness -p \"ta question\"");
        std::process::exit(1);
    }
}

fn run_tui(cfg: config::AppConfig) -> io::Result<()> {
    // La racine de la completion `@` est le `cwd` du harness : un `@` ne peut
    // proposer que ce que l'agent a le droit de lire.
    let root = cfg.cwd.clone();
    let engine = Engine::spawn(cfg);

    // Le hook avant tout le reste : une panique en pleine prise du terminal
    // doit deja savoir le rendre.
    term::hook_panic();
    enable_raw_mode()?;
    if let Err(error) = term::enter(&mut io::stdout()) {
        // Entree a moitie faite : le garde n'existe pas encore, on repare.
        term::restore();
        return Err(error);
    }
    let _guard = term::Guard;

    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let size = terminal.size()?;
    let mut app = App::new(size.width as usize, 1);
    app.set_root(root);
    app.push_line(banner());
    let mut approval: Option<Sender<bool>> = None;

    // On ne repeint que si quelque chose a change : un `draw` par tour de
    // boucle reecrit le curseur 20 fois par seconde pour rien, et c'est
    // exactement ce qui fait clignoter un terminal.
    let mut dirty = true;

    loop {
        if dirty {
            terminal.draw(|frame| ui::draw(frame, &mut app))?;
            dirty = false;
        }

        // Le moteur est un thread : on draine sans jamais bloquer le rendu.
        // Les morceaux de texte sont regroupes en UNE poussee par tour, sinon
        // on recoupe le transcript a chaque token.
        let mut text = String::new();
        let mut quitting = false;
        while let Some(message) = engine.try_recv() {
            dirty = true;
            match message {
                Out::Text(delta) => text.push_str(&delta),
                Out::Clear => {
                    text.clear();
                    app.clear_conversation();
                }
                Out::Line(line) => {
                    if !text.is_empty() {
                        app.push_line(&text);
                        text.clear();
                    }
                    app.push_line(&line);
                }
                Out::Note(note) => app.set_notice(note),
                Out::Busy(busy) => app.set_busy(busy),
                Out::Status(status) => app.status = status,
                Out::Diff(diff) => app.push_diff(&diff),
                Out::Approve { question, reply } => {
                    app.pending = Some(question);
                    approval = Some(reply);
                }
                Out::Exit => quitting = true,
            }
        }
        if !text.is_empty() {
            app.push_line(&text);
        }
        // Une notice qui expire doit partir toute seule : personne n'appuie sur
        // une touche pour faire disparaitre un message de deux secondes.
        if app.tick() {
            dirty = true;
        }
        if quitting {
            break;
        }

        if !event::poll(Duration::from_millis(30))? {
            continue;
        }
        dirty = true;
        match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                let rows = app.viewport.max(1);
                match app.on_key(key, rows) {
                    Action::Quit => break,
                    Action::Interrupt => {
                        engine.abort();
                        app.set_busy(false);
                        app.set_notice("interruption demandee");
                    }
                    Action::Submit(line) => engine.send(line),
                    Action::Approve(accepted) => {
                        if let Some(reply) = approval.take() {
                            let _ = reply.send(accepted);
                        }
                        app.pending = None;
                        app.set_notice(if accepted {
                            "outil autorise"
                        } else {
                            "outil refuse"
                        });
                    }
                    Action::Copy(text) => {
                        clipboard::copy(&text);
                        let lines = text.lines().count().max(1);
                        let chars = text.chars().count();
                        app.set_notice(format!("copie {lines} ligne(s) \u{00B7} {chars} car."));
                    }
                    Action::None => {}
                }
            }
            Event::Mouse(mouse) => {
                if let Action::Copy(text) = app.on_mouse(mouse) {
                    clipboard::copy(&text);
                    let lines = text.lines().count().max(1);
                    let chars = text.chars().count();
                    app.set_notice(format!("copie {lines} ligne(s) \u{00B7} {chars} car."));
                }
            }
            Event::Paste(text) => app.paste(&text),
            // Redimensionnement : le transcript se recoupe a la nouvelle largeur
            // (une ligne d'ecran = une ligne de transcript, sinon la selection
            // au caractere redeviendrait fausse). Le `clear` est la pour le
            // terminal, pas pour nous : il garde des cellules de l'ancienne
            // taille et le cadre se retrouve avec des trous.
            Event::Resize(width, _) => {
                app.set_width(width as usize);
                // Les colonnes de la selection pointaient sur l'ancien
                // recoupage : elles ne veulent plus rien dire.
                app.selection = None;
                terminal.clear()?;
            }
            // Retour dans la fenetre (alt-tab, autre bureau, terminal minimise).
            // Rien ne garantit que ce qui est affiche est encore ce qu'on a
            // peint : on jette le cache de ratatui et on repeint tout.
            Event::FocusGained => terminal.clear()?,
            _ => {}
        }
    }

    engine.shutdown();
    Ok(())
}

fn banner() -> &'static str {
    "harness (Rust) \u{2014} Entree envoie, Ctrl+C interrompt, Ctrl+Q quitte, /help liste les commandes.\n\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use harness::permissions::PermissionMode;
    use harness_core::providers::{ProviderConfig, ProviderId};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    fn mock_config(session_dir: PathBuf) -> AppConfig {
        AppConfig {
            provider: ProviderConfig {
                id: ProviderId::Mock,
                ..Default::default()
            },
            cwd: std::env::temp_dir(),
            session_dir,
            context_budget: 30_000,
            reserve_output: 4_096,
            max_steps: 3,
            max_output_tokens: None,
            temperature: Some(0.0),
            mode: PermissionMode::Auto,
            session: None,
            persist: true,
            max_output_chars: 8_000,
        }
    }

    fn screen(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal =
            Terminal::new(TestBackend::new(width, height)).expect("terminal de test");
        terminal.draw(|frame| ui::draw(frame, app)).expect("rendu");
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

    /// Le test qui ferme la boucle : une ligne tapee part dans le moteur REEL,
    /// la reponse revient par le canal et se RETROUVE DANS LE CADRE peint.
    /// C'est la seule facon de prouver que l'UI n'est pas juste un dessin vide.
    #[test]
    fn un_tour_complet_s_affiche_dans_le_cadre() {
        let dir = std::env::temp_dir().join(format!("harness-screen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let engine = Engine::spawn(mock_config(dir.join("sessions")));
        let mut app = App::new(60, 10);
        app.push_line(banner());

        engine.send("bonjour");
        let mut text = String::new();
        let mut idle = false;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            while let Some(out) = engine.try_recv() {
                match out {
                    Out::Text(delta) => text.push_str(&delta),
                    Out::Line(line) => app.push_line(&line),
                    Out::Status(status) => app.status = status,
                    Out::Busy(busy) => idle = !busy,
                    _ => {}
                }
            }
            if idle && !text.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        engine.shutdown();
        app.push_line(&text);

        let frame = screen(&mut app, 60, 12);
        assert!(frame.contains("(mock) provider pret"), "cadre:\n{frame}");
        assert!(
            frame.contains("mock/mock-1"),
            "la barre d'etat suit le provider:\n{frame}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
