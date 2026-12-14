//! Le moteur, dans son propre thread.
//!
//! Pourquoi un thread et pas de l'async : l'`Agent` est une boucle bloquante
//! (appel HTTP, outils, attente d'approbation). Un thread + deux canaux `mpsc`
//! donnent exactement la meme chose qu'un runtime, sans runtime.
//!
//! Une seule regle : l'UI ne touche JAMAIS l'`Agent`. Elle envoie une ligne,
//! elle recoit des evenements. Tout le reste (outils, session, permissions)
//! vit ici.

use crate::commands;
use crate::config::AppConfig;
use harness::agent::{Agent, AgentEvent, AgentOptions, ApproveFn, Level, StopReason};
use harness::permissions::{ApprovalRequest, PermissionMode};
use harness::platform::detect;
use harness::prompt::{PromptOptions, build_system_prompt};
use harness::session::SessionStore;
use harness::tokens::estimate_conversation_tokens;
use harness::tools::{Tool, ToolContext, ToolRegistry, ToolResult, default_tools};
use harness_core::providers::create_provider;
use harness_core::types::Provider;
use std::io;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

const ARGS_PREVIEW: usize = 120;

/// Ce que l'UI envoie.
pub enum Cmd {
    /// Une ligne tapee : commande `/...` ou prompt utilisateur.
    Line(String),
    Prompt(String),
    Shutdown,
}

/// Ce que le moteur renvoie.
pub enum Out {
    /// Délégation demandée par le modèle : tâche, permissions souhaitées, canal
    /// de réponse. Hors lecture seule, le studio demande d'abord l'accord de
    /// l'utilisateur avant de lancer le sous-agent.
    Delegate(String, PermissionMode, Sender<ToolResult>),
    Session(String),
    Previous(String),
    Finished(StopReason, String),
    Tool(String, String),
    /// Morceau de reponse du modele (a coller tel quel).
    Text(String),
    /// Ligne systeme deja mise en forme (finit par un saut de ligne).
    Line(String),
    Clear,
    /// Message ephemere pour la barre d'etat.
    Note(String),
    Busy(bool),
    Status(String),
    /// Diff d'une modification de fichier, en-tete `--- a/` compris. L'UI le
    /// replie ; le texte reste intact pour la selection.
    Diff(String),
    Read(String, String),
    /// Demande d'approbation : l'UI repond `true`/`false` sur `reply`.
    Approve {
        question: String,
        reply: Sender<bool>,
    },
    Exit,
}

pub struct Engine {
    cmd: Sender<Cmd>,
    out: Receiver<Out>,
    /// Partage avec l'UI : Ctrl+C annule meme si le moteur est bloque dans un
    /// appel HTTP (le thread ne peut pas lire le canal a ce moment-la).
    abort: Arc<AtomicBool>,
}

impl Engine {
    /// Creer deux canaux et lancer un thread ne peut pas echouer : un
    /// `io::Result` ici obligeait chaque appelant a un `?` mensonger.
    #[cfg(test)]
    pub fn spawn(cfg: AppConfig) -> Self {
        Self::start(cfg, false)
    }

    pub fn start(cfg: AppConfig, delegate: bool) -> Self {
        let (cmd_tx, cmd_rx) = channel::<Cmd>();
        let (out_tx, out_rx) = channel::<Out>();
        let abort = Arc::new(AtomicBool::new(false));
        let abort_thread = abort.clone();
        // `cfg` reste la propriete du thread ; `run` le prete a `build`.
        std::thread::spawn(move || run(&cfg, cmd_rx, out_tx, abort_thread, delegate));
        Self {
            cmd: cmd_tx,
            out: out_rx,
            abort,
        }
    }

    pub fn send(&self, line: impl Into<String>) {
        let _ = self.cmd.send(Cmd::Line(line.into()));
    }

    pub fn prompt(&self, text: String) {
        let _ = self.cmd.send(Cmd::Prompt(text));
    }

    pub fn abort(&self) {
        self.abort.store(true, Ordering::Relaxed);
    }

    pub fn shutdown(&self) {
        let _ = self.cmd.send(Cmd::Shutdown);
    }

    /// Non bloquant : la boucle de rendu ne doit jamais attendre le moteur.
    /// Les tests d'un seul tour ne demandent pas le diagnostic de deconnexion.
    #[cfg(test)]
    pub fn try_recv(&self) -> Option<Out> {
        self.out.try_recv().ok()
    }

    pub fn receive(&self) -> Result<Out, std::sync::mpsc::TryRecvError> {
        self.out.try_recv()
    }
}

/// Un agent pret a tourner : outils, prompt systeme, session, permissions.
pub struct Runtime {
    pub agent: Agent,
    pub provider: Arc<dyn Provider>,
    pub registry: Arc<ToolRegistry>,
}

/// Assemble l'agent. `notify` recoit les messages de demarrage (session reprise,
/// session non persistee) : l'appelant decide ou ils vont.
fn build(
    cfg: &AppConfig,
    notify: &dyn Fn(String),
    approve: Option<ApproveFn>,
    delegate: Option<Sender<Out>>,
) -> Runtime {
    let mut tools = default_tools();
    if let Some(tx) = delegate {
        tools.push(Box::new(Delegate(tx, cfg.mode)));
    }
    let registry = Arc::new(ToolRegistry::new(tools).expect("registre d'outils"));
    let platform = detect(&cfg.cwd);
    let provider: Arc<dyn Provider> = Arc::from(create_provider(&cfg.provider));
    let system_prompt = build_system_prompt(PromptOptions {
        cwd: &cfg.cwd,
        registry: &registry,
        platform: &platform,
        model: &cfg.model(),
        provider: cfg.provider.id.as_str(),
        extra: None,
    });

    let session = if cfg.session.is_some() {
        open_session(cfg, notify)
    } else {
        None
    };
    let history = session.as_ref().map_or_default(|store| store.messages());

    let abort = Arc::new(AtomicBool::new(false));
    let agent = Agent::new(AgentOptions {
        provider: provider.clone(),
        model: cfg.model(),
        registry: registry.clone(),
        system_prompt,
        cwd: cfg.cwd.clone(),
        history,
        max_steps: cfg.max_steps,
        context_budget: cfg.context_budget,
        reserve_output: cfg.reserve_output,
        max_output_tokens: cfg.max_output_tokens,
        temperature: cfg.temperature,
        policy: cfg.policy(),
        approve,
        non_interactive: false,
        abort,
        session,
        log: None,
        max_output_chars: cfg.max_output_chars,
    });
    Runtime {
        agent,
        provider,
        registry,
    }
}

struct Delegate(Sender<Out>, PermissionMode);

impl Tool for Delegate {
    fn name(&self) -> &'static str {
        "subagent"
    }
    fn description(&self) -> &'static str {
        "Delegue une mission autonome a un sous-agent sans historique. Lecture seule par defaut ; une autre permission doit etre approuvee par l'utilisateur. Renvoie le rapport."
    }
    fn read_only(&self) -> bool {
        true
    }
    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type":"object",
            "properties":{
                "task":{"type":"string","description":"Mission autonome, sans historique"},
                "mode":{
                    "type":"string",
                    "enum":["read-only","inherit","default","accept","auto"],
                    "description":"Permissions du sous-agent. read-only par defaut, inherit reprend celles du parent. Hors read-only, l'utilisateur confirme."
                }
            },
            "required":["task"]
        })
    }
    fn run(&self, args: &serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let Some(task) = args["task"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolResult::err("Mission absente");
        };
        let requested = args["mode"].as_str().unwrap_or("read-only");
        let mode = if requested.eq_ignore_ascii_case("inherit") {
            self.1
        } else {
            match PermissionMode::parse(requested) {
                Some(mode) => mode,
                None => {
                    return ToolResult::err(format!("Mode de permissions inconnu : {requested}"));
                }
            }
        };
        let (tx, rx) = channel();
        if self.0.send(Out::Delegate(task.into(), mode, tx)).is_err() {
            return ToolResult::err("Studio fermé");
        }
        // Le parent attend hors du thread d'affichage, mais reste interruptible.
        while !ctx.aborted() {
            match rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(result) => return result,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        ToolResult::err("Délégation interrompue")
    }
}

fn run(
    cfg: &AppConfig,
    cmd: Receiver<Cmd>,
    out: Sender<Out>,
    abort: Arc<AtomicBool>,
    delegate: bool,
) {
    let notify = |text: String| {
        let _ = out.send(Out::Note(text));
    };
    let approve = {
        let out = out.clone();
        Arc::new(move |request: &ApprovalRequest| -> bool {
            let detail = short(&request.args, ARGS_PREVIEW);
            let question = match &request.danger {
                Some(danger) => format!("{} {detail} \u{2014} {danger}", request.tool),
                None => format!("{} {detail}", request.tool),
            };
            let (reply_tx, reply_rx) = channel::<bool>();
            if out
                .send(Out::Approve {
                    question,
                    reply: reply_tx,
                })
                .is_err()
            {
                return false;
            }
            reply_rx.recv().unwrap_or(false)
        }) as ApproveFn
    };

    let Runtime {
        mut agent,
        provider,
        registry,
    } = build(cfg, &notify, Some(approve), delegate.then(|| out.clone()));
    // L'UI partage le drapeau d'annulation : Ctrl+C doit couper un appel HTTP
    // en cours, pas attendre la fin du tour.
    agent.set_abort(abort);

    if let Some(session) = agent.session() {
        let _ = out.send(Out::Session(session.meta.id.clone()));
        let mut reads = std::collections::HashMap::new();
        for message in agent.messages().iter().skip(1) {
            if let harness_core::types::Message::Assistant { tool_calls, .. } = message {
                for call in tool_calls.iter().filter(|c| c.name == "read_file") {
                    reads.insert(call.id.as_str(), read_title(&call.args_json));
                }
            }
            if let harness_core::types::Message::Tool {
                name,
                tool_call_id,
                content,
                is_error: false,
            } = message
                && name == "read_file"
            {
                let title = reads
                    .remove(tool_call_id.as_str())
                    .unwrap_or_else(|| name.clone());
                let _ = out.send(Out::Read(title, content.clone()));
                continue;
            }
            let prefix = match message {
                harness_core::types::Message::User { .. } => "\n› ",
                harness_core::types::Message::Tool { .. } => "  · ",
                _ => "",
            };
            let line = format!("{prefix}{}\n", message.content());
            // Une reponse du modele reprise d'une session se rend comme celle
            // qui vient d'arriver : Markdown. Le reste garde son style brut.
            if matches!(message, harness_core::types::Message::Assistant { .. }) {
                let _ = out.send(Out::Text(line));
            } else {
                let _ = out.send(Out::Line(line));
            }
        }
        if let Some(last) = agent
            .messages()
            .iter()
            .rev()
            .find(|m| matches!(m, harness_core::types::Message::Assistant { .. }))
        {
            let _ = out.send(Out::Previous(last.content().to_string()));
        }
    }
    let _ = out.send(Out::Status(status_line(cfg, &agent)));

    while let Ok(command) = cmd.recv() {
        match command {
            Cmd::Shutdown => break,
            Cmd::Line(line) if line.trim().is_empty() => {}
            Cmd::Line(line) if line.trim_start().starts_with('/') => {
                match commands::dispatch(&line, &mut agent, cfg, &registry, provider.as_ref()) {
                    Some(commands::Outcome::Render(text)) => {
                        let _ = out.send(Out::Line(format!("\n{text}\n")));
                        let _ = out.send(Out::Status(status_line(cfg, &agent)));
                    }
                    Some(commands::Outcome::Clear) => {
                        let _ = out.send(Out::Clear);
                        let _ = out.send(Out::Status(status_line(cfg, &agent)));
                    }
                    Some(commands::Outcome::Exit) => break,
                    None => {
                        // Une commande inconnue reste dans le transcript : un
                        // message ephemere disparait avant qu'on ait lu quoi.
                        let _ = out.send(Out::Line(format!(
                            "\ncommande inconnue: {line} (voir /help)\n"
                        )));
                    }
                }
            }
            Cmd::Line(line) | Cmd::Prompt(line) => {
                if cfg.persist
                    && agent.session().is_none()
                    && !line.trim().is_empty()
                    && let Some(store) = create_session(cfg, &notify)
                {
                    let _ = out.send(Out::Session(store.meta.id.clone()));
                    agent.set_session(Some(store));
                }
                let _ = out.send(Out::Busy(true));
                let _ = out.send(Out::Line(format!("\n\u{203A} {}\n\n", line.trim())));
                let mut finished = (StopReason::Error, String::new());
                let mut reads = std::collections::HashMap::new();
                agent.send(&line, &mut |mut event| {
                    match &mut event {
                        AgentEvent::Done {
                            stop_reason, text, ..
                        } => {
                            finished = (*stop_reason, std::mem::take(text));
                        }
                        AgentEvent::ToolResult {
                            name,
                            ok: true,
                            preview,
                            ..
                        } => {
                            let _ = out.send(Out::Tool(name.clone(), preview.clone()));
                        }
                        _ => {}
                    }
                    forward(event, &out, &mut reads)
                });
                let _ = out.send(Out::Busy(false));
                let _ = out.send(Out::Status(status_line(cfg, &agent)));
                let _ = out.send(Out::Finished(finished.0, finished.1));
            }
        }
    }
    let _ = out.send(Out::Exit);
}

fn read_title(args: &str) -> String {
    let args: serde_json::Value = serde_json::from_str(args).unwrap_or_default();
    format!(
        "read_file · {}",
        short(args["path"].as_str().unwrap_or("fichier"), 64)
    )
}

/// Traduit un evenement d'agent en ce que l'UI sait peindre.
fn forward(
    event: AgentEvent,
    out: &Sender<Out>,
    reads: &mut std::collections::HashMap<String, String>,
) -> ControlFlow<()> {
    match event {
        AgentEvent::Text { delta } => {
            if out.send(Out::Text(delta)).is_err() {
                return ControlFlow::Break(());
            }
        }
        AgentEvent::TurnStart { step } if step > 1 => {
            let _ = out.send(Out::Line(format!("\n\u{00B7} etape {step}\n")));
        }
        // La reflexion n'est pas peinte : elle double le texte utile et rend la
        // selection penible. Elle reste dans la session JSONL. Le premier tour
        // n'annonce pas d'etape : ce serait du bruit avant la premiere reponse.
        AgentEvent::Reasoning { .. } | AgentEvent::TurnStart { .. } => {}
        AgentEvent::ToolRequest { call, args_ok } => {
            if call.name == "read_file" && args_ok {
                // Plusieurs lectures peuvent être en vol : associer par id et non par ordre.
                reads.insert(call.id, read_title(&call.args_json));
                return ControlFlow::Continue(());
            }
            let suffix = if args_ok {
                ""
            } else {
                "  (arguments JSON invalides)"
            };
            let _ = out.send(Out::Line(format!(
                "\n\u{25B8} {}({}){suffix}\n",
                call.name,
                short(&call.args_json, ARGS_PREVIEW)
            )));
        }
        AgentEvent::ToolResult {
            id,
            name,
            ok,
            preview,
            ms,
            content,
        } => {
            if name == "read_file" && ok {
                let title = reads.remove(&id).unwrap_or(name);
                let _ = out.send(Out::Read(format!("{title} · {ms} ms"), content));
                return ControlFlow::Continue(());
            }
            let mark = if ok { '\u{2713}' } else { '\u{2717}' };
            // Un outil qui a modifie un fichier joint son diff a son resultat.
            // On l'envoie comme un BLOC et pas comme une ligne : un diff aplati
            // perd ses `+`/`-`, donc la seule information qu'il porte.
            let (message, diff) = match content.find("\n--- a/") {
                Some(at) => (&content[..at], Some(&content[at + 1..])),
                None => (content.as_str(), None),
            };
            // Le message d'un outil qui a ecrit tient en une ligne ; sinon c'est
            // la preview qui la tient, comme avant.
            let flat = if diff.is_some() {
                short(message, ARGS_PREVIEW)
            } else {
                preview.split_whitespace().collect::<Vec<_>>().join(" ")
            };
            let _ = out.send(Out::Line(format!(
                "  {mark} {name} \u{00B7} {ms} ms \u{00B7} {flat}\n"
            )));
            if let Some(diff) = diff {
                let _ = out.send(Out::Diff(diff.to_string()));
            }
        }
        AgentEvent::Notice { level, text } => {
            let prefix = match level {
                Level::Info => "\u{2139}",
                Level::Warn => "!",
                Level::Error => "\u{2717}",
            };
            let _ = out.send(Out::Line(format!("  {prefix} {text}\n")));
        }
        AgentEvent::Context {
            before_tokens,
            after_tokens,
            dropped_segments,
            truncated_tool_results,
        } => {
            let _ = out.send(Out::Line(format!(
                "  \u{00B7} contexte {before_tokens} \u{2192} {after_tokens} tokens \
                 ({dropped_segments} segment(s) retire(s), {truncated_tool_results} resultat(s) tronque(s))\n"
            )));
        }
        AgentEvent::Usage { usage } => {
            let _ = out.send(Out::Note(format!(
                "{} tokens entree \u{00B7} {} sortie",
                usage.input_tokens, usage.output_tokens
            )));
        }
        AgentEvent::Done {
            stop_reason, steps, ..
        } => {
            if stop_reason == StopReason::Completed {
                let _ = out.send(Out::Line("\n".into()));
            } else {
                let _ = out.send(Out::Line(format!(
                    "\n  \u{00B7} arret ({}) apres {steps} etape(s)\n",
                    stop_reason.as_str()
                )));
            }
        }
    }
    ControlFlow::Continue(())
}

fn open_session(cfg: &AppConfig, notify: &dyn Fn(String)) -> Option<Arc<SessionStore>> {
    if !cfg.persist {
        return None;
    }
    if let Some(id) = &cfg.session {
        match SessionStore::open(&cfg.session_dir, id) {
            Ok(store) if cfg.owns_session(&store.meta.cwd) => {
                notify(format!("session reprise : {}", store.meta.id));
                return Some(Arc::new(store));
            }
            Ok(_) => notify("Session d'un autre projet · nouvelle session".into()),
            Err(error) => notify(format!(
                "session {id} illisible ({error}), nouvelle session"
            )),
        }
    }
    None
}

fn create_session(cfg: &AppConfig, notify: &dyn Fn(String)) -> Option<Arc<SessionStore>> {
    let cwd = cfg.cwd.display().to_string();
    match SessionStore::create(
        &cfg.session_dir,
        &cwd,
        cfg.provider.id.as_str(),
        &cfg.model(),
    ) {
        Ok(store) => Some(Arc::new(store)),
        Err(error) => {
            notify(format!("session non persistee : {error}"));
            None
        }
    }
}

/// Mode non interactif : on envoie un prompt, on imprime la reponse, on sort.
/// Les outils et l'etat de session restent visibles sur stderr, pour garder
/// stdout propre (pipe, redirection, `| jq`).
///
/// Pas de `Result` : toutes les ecritures sont volontairement ignorees (un
/// stdout ferme, `| head`, ne doit pas transformer l'agent en panic). Rendre un
/// `Result` toujours `Ok` promettait une erreur qui ne peut pas arriver.
pub fn run_once(cfg: &AppConfig, prompt: &str) {
    use std::io::Write;

    let notify = |text: String| eprintln!("  \u{00B7} {text}");
    let approve = |request: &ApprovalRequest| -> bool {
        eprintln!(
            "  \u{2717} {} refuse (mode non interactif, utiliser --yolo pour autoriser)",
            request.tool
        );
        false
    };
    let Runtime { mut agent, .. } = build(cfg, &notify, Some(Arc::new(approve)), None);
    if cfg.persist && agent.session().is_none() && !prompt.trim().is_empty() {
        agent.set_session(create_session(cfg, &notify));
    }
    let stdout = io::stdout();
    let mut out = stdout.lock();
    agent.send(prompt, &mut |event| {
        match event {
            AgentEvent::Text { delta } => {
                let _ = out.write_all(delta.as_bytes());
                let _ = out.flush();
            }
            AgentEvent::ToolRequest { call, .. } => {
                let _ = out.flush();
                eprintln!(
                    "  \u{25B8} {}({})",
                    call.name,
                    short(&call.args_json, ARGS_PREVIEW)
                );
            }
            AgentEvent::ToolResult {
                name,
                ok,
                preview,
                ms,
                ..
            } => {
                let mark = if ok { '\u{2713}' } else { '\u{2717}' };
                eprintln!(
                    "  {mark} {name} \u{00B7} {ms} ms \u{00B7} {}",
                    short(&preview, 80)
                );
            }
            AgentEvent::Notice { level, text } => {
                let prefix = match level {
                    Level::Info => "\u{2139}",
                    Level::Warn => "!",
                    Level::Error => "\u{2717}",
                };
                eprintln!("  {prefix} {text}");
            }
            _ => {}
        }
        ControlFlow::Continue(())
    });
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

pub fn status_line(cfg: &AppConfig, agent: &Agent) -> String {
    let tokens = estimate_conversation_tokens(agent.messages());
    let mode = agent
        .policy()
        .lock()
        .map_or(PermissionMode::Default, |policy| policy.mode);
    // Le budget avec le total : `~1234/30000 tok` dit si on est pres du bord,
    // `~1234 tok` ne dit rien. C'est la seule information qui aide a decider
    // d'un /compact avant que la troncature ne s'en charge.
    format!(
        "{} \u{00B7} {} \u{00B7} ~{tokens}/{} tok",
        cfg.label(),
        mode.as_str(),
        cfg.context_budget
    )
}

/// Troncature sur UNE ligne : un panneau de terminal ne doit pas exploser
/// parce qu'un outil a recu un argument de 4 Ko.
pub fn short(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        return flat;
    }
    let mut out: String = flat.chars().take(limit.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_core::providers::{ProviderConfig, ProviderId};
    use std::time::{Duration, Instant};

    fn mock_config(session_dir: std::path::PathBuf) -> AppConfig {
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

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("harness-engine-{tag}-{}", std::process::id()))
    }

    #[test]
    fn cancelling_parent_unblocks_delegation() {
        let (tx, rx) = channel();
        let abort = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let task = scope.spawn(|| {
                let mut ctx = ToolContext::new(".", 100);
                ctx.abort = Some(&abort);
                Delegate(tx, PermissionMode::ReadOnly)
                    .run(&serde_json::json!({"task":"analyse"}), &ctx)
            });
            let Out::Delegate(_, _, reply) = rx.recv_timeout(Duration::from_secs(2)).unwrap()
            else {
                panic!()
            };
            abort.store(true, Ordering::Relaxed);
            assert!(task.join().unwrap().is_error);
            assert!(reply.send(ToolResult::ok("trop tard")).is_err());
        });
    }

    /// Le mode par defaut reste la lecture seule ; `inherit` reprend celui du
    /// parent, et un mode inconnu ne part jamais en délégation.
    #[test]
    fn delegation_resolves_its_permission_mode() {
        let (tx, rx) = channel();
        for (args, expected) in [
            (serde_json::json!({"task":"a"}), PermissionMode::ReadOnly),
            (
                serde_json::json!({"task":"b","mode":"inherit"}),
                PermissionMode::Accept,
            ),
            (
                serde_json::json!({"task":"c","mode":"auto"}),
                PermissionMode::Auto,
            ),
        ] {
            std::thread::scope(|scope| {
                let tx = tx.clone();
                // Le contexte n'est pas Send : il nait dans le thread.
                let task = scope.spawn(move || {
                    let ctx = ToolContext::new(".", 100);
                    Delegate(tx, PermissionMode::Accept).run(&args, &ctx)
                });
                let Out::Delegate(_, mode, reply) =
                    rx.recv_timeout(Duration::from_secs(2)).unwrap()
                else {
                    panic!()
                };
                assert_eq!(mode, expected);
                let _ = reply.send(ToolResult::ok("fini"));
                assert!(!task.join().unwrap().is_error);
            });
        }
        let ctx = ToolContext::new(".", 100);
        let result = Delegate(tx, PermissionMode::ReadOnly)
            .run(&serde_json::json!({"task":"d","mode":"turbo"}), &ctx);
        assert!(result.is_error && result.content.contains("turbo"));
        assert!(
            rx.try_recv().is_err(),
            "aucune délégation pour un mode invalide"
        );
    }

    /// Le test qui compte : une ligne tapee traverse le moteur REEL (agent +
    /// outils + session) et revient sous forme de texte.
    #[test]
    fn un_tour_traverse_le_moteur_et_revient_en_texte() {
        let dir = temp_dir("tour");
        let _ = std::fs::remove_dir_all(&dir);
        let engine = Engine::spawn(mock_config(dir.join("sessions")));

        engine.send("bonjour");
        let mut text = String::new();
        let mut idle = false;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            while let Some(out) = engine.try_recv() {
                match out {
                    Out::Text(delta) => text.push_str(&delta),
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

        assert!(
            text.contains("(mock) provider pret"),
            "texte recu: {text:?}"
        );
        let sessions = SessionStore::inspect(&dir.join("sessions"));
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].messages, 2);
        assert_eq!(sessions[0].first_user.as_deref(), Some("bonjour"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_only_resets_history_after_a_successful_rewrite() {
        let dir = temp_dir("clear");
        let cfg = mock_config(dir.clone());
        let Runtime {
            mut agent,
            provider,
            registry,
        } = build(&cfg, &|_| {}, None, None);
        assert!(agent.session().is_none());
        agent.set_session(create_session(&cfg, &|_| {}));
        agent.send("bonjour", &mut |_| ControlFlow::Continue(()));
        let store = agent.session().unwrap();
        let tmp = store.file.with_extension("jsonl.tmp");
        // Un dossier a la place du fichier temporaire simule une erreur
        // d'ecriture meme quand le test a des droits etendus.
        std::fs::create_dir(&tmp).unwrap();
        let clear = |agent: &mut Agent| {
            commands::dispatch("/clear", agent, &cfg, &registry, provider.as_ref())
        };
        assert!(matches!(
            clear(&mut agent),
            Some(commands::Outcome::Render(_))
        ));
        assert_eq!(agent.messages().len(), 3);
        std::fs::remove_dir(tmp).unwrap();
        assert!(matches!(clear(&mut agent), Some(commands::Outcome::Clear)));
        assert_eq!(agent.messages().len(), 1);
        let saved = SessionStore::open(&dir, &store.meta.id).unwrap();
        assert!(saved.messages().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn une_commande_garde_le_moteur_hors_du_modele() {
        let dir = temp_dir("cmd");
        let _ = std::fs::remove_dir_all(&dir);
        let engine = Engine::spawn(mock_config(dir.join("sessions")));
        engine.send("/help");
        let mut seen = String::new();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) && !seen.contains("/compact") {
            if let Some(Out::Line(line)) = engine.try_recv() {
                seen.push_str(&line);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        engine.shutdown();
        assert!(seen.contains("/compact"), "aide recue: {seen:?}");
        assert!(!dir.join("sessions").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn une_commande_en_erreur_le_dit_dans_le_transcript() {
        let dir = temp_dir("nope");
        let _ = std::fs::remove_dir_all(&dir);
        let engine = Engine::spawn(mock_config(dir.join("sessions")));
        engine.send("/mode bancal");
        let mut seen = String::new();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) && seen.is_empty() {
            if let Some(Out::Line(line)) = engine.try_recv() {
                seen.push_str(&line);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        engine.shutdown();
        assert!(seen.contains("bancal"), "retour: {seen:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn short_aplatit_et_borne() {
        assert_eq!(short("a  b\nc", 40), "a b c");
        assert_eq!(short("abcdefghij", 5), "abcd\u{2026}");
        assert_eq!(short("abcd", 4), "abcd");
    }

    /// La couture qui compte : un outil qui a ecrit joint son diff a son
    /// resultat. Sans ce test, un changement de message dans `fs.rs` ferait
    /// disparaitre le diff de l'ecran en silence — le modele, lui, le verrait
    /// toujours.
    #[test]
    fn un_outil_qui_ecrit_envoie_son_diff_comme_un_bloc() {
        let (tx, rx) = channel();
        let content = "modifie src/x.rs (1 remplacement(s))\n--- a/src/x.rs\n\
                       +++ b/src/x.rs\n@@ -1,1 +1,1 @@\n-vieux\n+neuf";
        let _ = forward(
            AgentEvent::ToolResult {
                id: "1".into(),
                name: "edit_file".into(),
                ok: true,
                preview: "modifie src/x.rs".into(),
                ms: 3,
                content: content.into(),
            },
            &tx,
            &mut std::collections::HashMap::new(),
        );
        let outs: Vec<Out> = rx.try_iter().collect();
        match (outs.first(), outs.get(1)) {
            (Some(Out::Line(line)), Some(Out::Diff(diff))) => {
                assert!(line.contains("edit_file"), "{line}");
                assert!(diff.starts_with("--- a/src/x.rs"), "{diff}");
            }
            _ => panic!("attendu une ligne puis un bloc de diff"),
        }
    }

    #[test]
    fn parallel_reads_keep_their_path_and_body() {
        let (tx, rx) = channel();
        let mut reads = std::collections::HashMap::new();
        for id in ["2", "3"] {
            let _ = forward(
                AgentEvent::ToolRequest {
                    call: harness_core::types::ToolCall {
                        id: id.into(),
                        name: "read_file".into(),
                        args_json: format!(r#"{{"path":"{id}.rs"}}"#),
                    },
                    args_ok: true,
                },
                &tx,
                &mut reads,
            );
        }
        let _ = forward(
            AgentEvent::ToolResult {
                id: "2".into(),
                name: "read_file".into(),
                ok: true,
                preview: "1| alpha…".into(),
                ms: 1,
                content: "1| alpha\n2| beta".into(),
            },
            &tx,
            &mut reads,
        );
        let outs: Vec<Out> = rx.try_iter().collect();
        assert_eq!(outs.len(), 1);
        match &outs[0] {
            Out::Read(title, body) => {
                assert!(title.contains("2.rs"));
                assert_eq!(body, "1| alpha\n2| beta");
            }
            _ => panic!("bloc de lecture attendu"),
        }
    }
}
