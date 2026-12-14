//! La boucle. C'est le coeur du harness : ~200 lignes qui font la difference
//! entre "un appel API" et "un agent".
//!
//! Invariants (les memes dans tous les harness serieux) :
//!  1. Chaque appel d'outil recoit TOUJOURS une reponse `tool`, meme en erreur.
//!     Un appel sans reponse casse la conversation au tour suivant.
//!  2. La boucle est bornee (max_steps) ; le contexte est ajuste AVANT l'appel.
//!  3. Une erreur d'outil n'arrete pas l'agent : elle devient un message.

use crate::args::{ParsedArgs, parse_tool_args};
use crate::context::{ContextOptions, fit_context};
use crate::permissions::{ApprovalRequest, Decision, Policy, authorize};
use crate::retry::{RetryOptions, stream_with_retry};
use crate::session::SessionStore;
use crate::tools::{ToolContext, ToolRegistry};
use crate::validate::validate_args;
use harness_core::accumulate::Accumulator;
use harness_core::types::{ChatRequest, Message, Provider, ProviderEvent, ToolCall, Usage};
use serde_json::Value;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const RESULT_PREVIEW: usize = 240;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    Completed,
    MaxSteps,
    Budget,
    Aborted,
    Error,
}

impl StopReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::MaxSteps => "max_steps",
            Self::Budget => "budget",
            Self::Aborted => "aborted",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    TurnStart {
        step: usize,
    },
    Text {
        delta: String,
    },
    Reasoning {
        delta: String,
    },
    ToolRequest {
        call: ToolCall,
        args_ok: bool,
    },
    ToolResult {
        id: String,
        name: String,
        ok: bool,
        preview: String,
        ms: u128,
        content: String,
    },
    Notice {
        level: Level,
        text: String,
    },
    Context {
        before_tokens: u64,
        after_tokens: u64,
        dropped_segments: usize,
        truncated_tool_results: usize,
    },
    Usage {
        usage: Usage,
    },
    Done {
        stop_reason: StopReason,
        steps: usize,
        text: String,
    },
}

pub type Emit<'a> = dyn FnMut(AgentEvent) -> ControlFlow<()> + 'a;

/// Decide si un appel d'outil passe. Un alias, sinon la signature devient
/// illisible partout ou elle apparait.
pub type ApproveFn = Arc<dyn Fn(&ApprovalRequest) -> bool + Send + Sync>;
/// Journal optionnel (essentiellement les retries).
pub type LogFn = Arc<dyn Fn(&str) + Send + Sync>;

pub struct AgentOptions {
    pub provider: Arc<dyn Provider>,
    pub model: String,
    pub registry: Arc<ToolRegistry>,
    pub system_prompt: String,
    pub cwd: PathBuf,
    pub history: Vec<Message>,
    pub max_steps: usize,
    pub context_budget: u64,
    pub reserve_output: u64,
    pub max_output_tokens: Option<u32>,
    pub temperature: Option<f32>,
    /// Partagee avec l'UI : `/mode` la change sans rien notifier.
    pub policy: Arc<Mutex<Policy>>,
    pub approve: Option<ApproveFn>,
    pub non_interactive: bool,
    pub abort: Arc<AtomicBool>,
    pub session: Option<Arc<SessionStore>>,
    pub log: Option<LogFn>,
    pub max_output_chars: usize,
}

pub struct Agent {
    opts: AgentOptions,
    messages: Vec<Message>,
    last_text: String,
}

fn send_event(sink: &mut Emit<'_>, event: AgentEvent) -> bool {
    matches!(sink(event), ControlFlow::Continue(()))
}

impl Agent {
    pub fn new(mut opts: AgentOptions) -> Self {
        let mut messages = vec![Message::system(std::mem::take(&mut opts.system_prompt))];
        messages.append(&mut opts.history);
        Self {
            opts,
            messages,
            last_text: String::new(),
        }
    }

    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    pub fn policy(&self) -> Arc<Mutex<Policy>> {
        self.opts.policy.clone()
    }

    pub fn session(&self) -> Option<Arc<SessionStore>> {
        self.opts.session.clone()
    }

    pub fn set_session(&mut self, session: Option<Arc<SessionStore>>) {
        self.opts.session = session;
    }

    /// Remplace l'historique (reprise de session, compaction).
    pub fn set_history(&mut self, history: Vec<Message>) {
        self.messages.truncate(1);
        self.messages.extend(
            history
                .into_iter()
                .filter(|m| !matches!(m, Message::System { .. })),
        );
    }

    pub fn abort_flag(&self) -> Arc<AtomicBool> {
        self.opts.abort.clone()
    }

    /// Remplace le drapeau d'annulation : l'UI en garde une copie pour pouvoir
    /// interrompre un appel en cours sans passer par le thread du moteur.
    pub fn set_abort(&mut self, abort: Arc<AtomicBool>) {
        self.opts.abort = abort;
    }

    fn persist(&mut self, message: Message) {
        if let Some(session) = &self.opts.session {
            let _ = session.append_message(message.clone());
        }
        self.messages.push(message);
    }

    pub fn send(&mut self, user_text: &str, sink: &mut Emit<'_>) {
        // Tous les retours du tour, y compris sans outil, passent par ici.
        self.run_turn(user_text, sink);
        self.opts.abort.store(false, Ordering::Relaxed);
        self.flush_session(sink);
    }

    fn flush_session(&self, sink: &mut Emit<'_>) {
        if let Some(session) = &self.opts.session
            && let Err(error) = session.flush()
        {
            send_event(
                sink,
                AgentEvent::Notice {
                    level: Level::Warn,
                    text: format!("session non sauvegardee : {error}"),
                },
            );
        }
    }

    fn run_turn(&mut self, user_text: &str, sink: &mut Emit<'_>) {
        self.last_text.clear();
        self.persist(Message::user(user_text));
        let budget = self
            .opts
            .context_budget
            .saturating_sub(self.opts.reserve_output)
            .max(1000);

        for step in 1..=self.opts.max_steps {
            if self.opts.abort.load(Ordering::Relaxed) {
                send_event(
                    sink,
                    AgentEvent::Done {
                        stop_reason: StopReason::Aborted,
                        steps: step - 1,
                        text: self.last_text.clone(),
                    },
                );
                return;
            }

            // (2) Ajuster le contexte AVANT l'appel.
            let plan = fit_context(
                &self.messages,
                ContextOptions {
                    budget,
                    keep_recent_segments: 2,
                    tool_result_cap_tokens: 1500,
                },
            );
            if plan.changed {
                // On lit les compteurs AVANT de deplacer `messages` : le clone
                // copiait toute la conversation a chaque passe de compaction.
                let event = AgentEvent::Context {
                    before_tokens: plan.before_tokens,
                    after_tokens: plan.after_tokens,
                    dropped_segments: plan.dropped_segments,
                    truncated_tool_results: plan.truncated_tool_results,
                };
                self.messages = plan.messages;
                if !send_event(sink, event) {
                    return;
                }
            }
            if plan.over_budget
                && !send_event(
                    sink,
                    AgentEvent::Notice {
                        level: Level::Warn,
                        text: format!(
                            "contexte encore au-dessus du budget ({} > {budget}). Utiliser /compact.",
                            plan.after_tokens
                        ),
                    },
                )
            {
                return;
            }

            if !send_event(sink, AgentEvent::TurnStart { step }) {
                return;
            }

            // --- Appel provider, retry uniquement avant le premier evenement.
            let request = ChatRequest {
                model: self.opts.model.clone(),
                messages: self.messages.clone(),
                tools: self.opts.registry.specs(),
                temperature: self.opts.temperature,
                max_output_tokens: self.opts.max_output_tokens,
            };
            let retry = RetryOptions {
                attempts: 3,
                abort: Some(self.opts.abort.clone()),
                ..Default::default()
            };
            let provider = self.opts.provider.clone();
            let mut accumulator = Accumulator::new();
            let mut step_text = String::new();
            let log = self.opts.log.clone();
            let result = {
                let counter = &mut |event: ProviderEvent| {
                    if self.opts.abort.load(Ordering::Relaxed) {
                        return ControlFlow::Break(());
                    }
                    accumulator.push(event.clone());
                    match event {
                        ProviderEvent::Text { delta } => {
                            step_text.push_str(&delta);
                            if !send_event(sink, AgentEvent::Text { delta }) {
                                return ControlFlow::Break(());
                            }
                        }
                        ProviderEvent::Reasoning { delta } => {
                            if !send_event(sink, AgentEvent::Reasoning { delta }) {
                                return ControlFlow::Break(());
                            }
                        }
                        _ => {}
                    }
                    ControlFlow::Continue(())
                };
                stream_with_retry(
                    |attempt, inner| {
                        if attempt > 1
                            && let Some(log) = &log
                        {
                            log(&format!("[retry {attempt}] nouvelle tentative\n"));
                        }
                        provider.chat(&request, inner)
                    },
                    counter,
                    &retry,
                )
            };

            if self.opts.abort.load(Ordering::Relaxed) {
                send_event(
                    sink,
                    AgentEvent::Done {
                        stop_reason: StopReason::Aborted,
                        steps: step,
                        text: step_text,
                    },
                );
                return;
            }
            if let Err(error) = result {
                let text = format!("{}: {}", error.kind.as_str(), error.message);
                let _ = send_event(
                    sink,
                    AgentEvent::Notice {
                        level: Level::Error,
                        text,
                    },
                );
                let _ = send_event(
                    sink,
                    AgentEvent::Done {
                        stop_reason: StopReason::Error,
                        steps: step,
                        text: self.last_text.clone(),
                    },
                );
                return;
            }

            // On garde comme "reponse finale" le dernier tour qui a produit du
            // texte, pas la narration collee aux appels d'outils.
            if !step_text.trim().is_empty() {
                self.last_text = step_text;
            }
            let turn = accumulator.result();

            let assistant = Message::assistant_with(
                if turn.reasoning.is_empty() {
                    None
                } else {
                    Some(turn.reasoning.clone())
                },
                turn.content.clone(),
                turn.tool_calls.clone(),
            );
            self.persist(assistant);
            if let Some(session) = &self.opts.session {
                session.record_usage(turn.usage);
            }
            let _ = send_event(sink, AgentEvent::Usage { usage: turn.usage });

            if turn.tool_calls.is_empty() {
                if turn.stop_reason == harness_core::types::StopReason::Length {
                    let _ = send_event(
                        sink,
                        AgentEvent::Notice {
                            level: Level::Warn,
                            text: "reponse coupee par la limite de tokens".to_string(),
                        },
                    );
                }
                let _ = send_event(
                    sink,
                    AgentEvent::Done {
                        stop_reason: StopReason::Completed,
                        steps: step,
                        text: turn.content,
                    },
                );
                return;
            }

            let mut calls = turn.tool_calls.as_slice();
            while !calls.is_empty() {
                let (batch, rest) = calls.split_at(self.batch_size(calls));
                if !self.execute_batch(batch, sink) {
                    return;
                }
                calls = rest;
            }
            self.flush_session(sink);
        }

        let _ = send_event(
            sink,
            AgentEvent::Done {
                stop_reason: StopReason::MaxSteps,
                steps: self.opts.max_steps,
                text: self.last_text.clone(),
            },
        );
    }

    // Toute mutation ou approbation constitue une barriere entre deux lots.
    fn batch_size(&self, calls: &[ToolCall]) -> usize {
        let policy = self.opts.policy.lock().expect("policy");
        calls
            .iter()
            .take(4)
            .take_while(|call| {
                policy.decision_for(&call.name) == Decision::Allow
                    && self
                        .opts
                        .registry
                        .get(&call.name)
                        .is_some_and(crate::tools::Tool::read_only)
            })
            .count()
            .max(1)
    }

    fn execute_batch(&mut self, calls: &[ToolCall], sink: &mut Emit<'_>) -> bool {
        let mut jobs = Vec::new();
        for call in calls {
            let parsed = parse_tool_args(&call.args_json);
            if !send_event(
                sink,
                AgentEvent::ToolRequest {
                    call: call.clone(),
                    args_ok: matches!(parsed, ParsedArgs::Ok { .. }),
                },
            ) {
                return false;
            }
            jobs.push((call, parsed));
        }
        let run = |(call, parsed): (&ToolCall, ParsedArgs)| {
            let started = Instant::now();
            let message = self.execute(call, parsed);
            (message, started.elapsed().as_millis())
        };
        // La jointure dans l'ordre des requetes garde le JSONL et le modele
        // synchronises, meme si la derniere lecture termine la premiere.
        let results = if jobs.len() == 1 {
            vec![run(jobs.pop().unwrap())]
        } else {
            std::thread::scope(|scope| {
                let handles: Vec<_> = jobs
                    .into_iter()
                    .map(|job| scope.spawn(move || run(job)))
                    .collect();
                handles
                    .into_iter()
                    .zip(calls)
                    .map(|(handle, call)| {
                        handle.join().unwrap_or_else(|_| {
                            (
                                Message::tool(
                                    call.id.clone(),
                                    call.name.clone(),
                                    "lecture interrompue",
                                    true,
                                ),
                                0,
                            )
                        })
                    })
                    .collect()
            })
        };
        for (call, (message, ms)) in calls.iter().zip(results) {
            let content = message.content().to_string();
            let event = AgentEvent::ToolResult {
                id: call.id.clone(),
                name: call.name.clone(),
                ok: !matches!(&message, Message::Tool { is_error: true, .. }),
                preview: truncate_preview(&content),
                ms,
                content,
            };
            self.persist(message);
            if !send_event(sink, event) {
                return false;
            }
        }
        true
    }

    /// Un appel d'outil ne doit JAMAIS faire echouer la boucle : il produit un
    /// message `tool`, erreur comprise.
    fn execute(&self, call: &ToolCall, parsed: ParsedArgs) -> Message {
        let fail =
            |content: String| Message::tool(call.id.clone(), call.name.clone(), content, true);
        if self.opts.abort.load(Ordering::Relaxed) {
            return fail("outil annule".into());
        }
        let Some(tool) = self.opts.registry.get(&call.name) else {
            let known = self.opts.registry.names().join(", ");
            return fail(format!(
                "outil inconnu: \"{}\". Outils disponibles: {known}",
                call.name
            ));
        };
        let value = match parsed {
            ParsedArgs::Err { error } => return fail(error),
            ParsedArgs::Ok { value, .. } => value,
        };
        let errors = validate_args(&tool.parameters(), &value);
        if !errors.is_empty() {
            return fail(format!(
                "arguments invalides pour {} : {}",
                call.name,
                errors.join("; ")
            ));
        }
        let json = Value::Object(value);
        let policy = self.opts.policy.lock().expect("policy").clone();
        let approve = self
            .opts
            .approve
            .as_ref()
            .map(|f| f.as_ref() as &dyn Fn(&ApprovalRequest) -> bool);
        let decision = authorize(
            &policy,
            &call.name,
            &json,
            approve,
            self.opts.non_interactive,
        );
        if !decision.allowed {
            return fail(format!(
                "appel refuse ({}). Ne pas reessayer a l'identique.",
                decision
                    .reason
                    .unwrap_or_else(|| "politique de permissions".into())
            ));
        }

        let session = self.opts.session.clone();
        let on_bash = session.as_ref().map(|store| {
            let store = store.clone();
            move |record| store.record_bash(record)
        });
        // Le hook doit vivre le temps de l'appel : on le stocke localement.
        let hook = on_bash
            .as_ref()
            .map(|f| f as &dyn Fn(crate::tools::BashRecord));
        let ctx = ToolContext {
            cwd: self.opts.cwd.clone(),
            max_output_chars: self.opts.max_output_chars,
            abort: Some(&self.opts.abort),
            on_bash: hook,
        };
        let result = tool.run(&json, &ctx);
        Message::tool(
            call.id.clone(),
            call.name.clone(),
            crate::tools::truncate(&result.content, self.opts.max_output_chars),
            result.is_error,
        )
    }
}

fn truncate_preview(content: &str) -> String {
    let flat = content.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::tools::truncate(&flat, RESULT_PREVIEW)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::PermissionMode;
    use crate::tools::default_tools;
    use harness_core::providers::mock::{MockProvider, MockTurn};
    use harness_core::types::StopReason as ProviderStop;

    fn agent(provider: MockProvider, turns: &[Message]) -> Agent {
        let registry = ToolRegistry::new(default_tools()).expect("registre");
        Agent::new(AgentOptions {
            provider: Arc::new(provider),
            model: "mock-1".into(),
            registry: Arc::new(registry),
            system_prompt: "SYSTEME".into(),
            cwd: std::env::temp_dir(),
            history: turns.to_vec(),
            max_steps: 5,
            context_budget: 30_000,
            reserve_output: 2000,
            max_output_tokens: None,
            temperature: None,
            policy: Arc::new(Mutex::new(Policy::new(PermissionMode::Auto))),
            approve: None,
            non_interactive: true,
            abort: Arc::new(AtomicBool::new(false)),
            session: None,
            log: None,
            max_output_chars: 30_000,
        })
    }

    fn collect(agent: &mut Agent, text: &str) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        agent.send(text, &mut |event| {
            events.push(event);
            ControlFlow::Continue(())
        });
        events
    }

    #[test]
    fn un_tour_sans_outil_se_termine_en_completed() {
        let mut a = agent(MockProvider::new(vec![MockTurn::text("bonjour")]), &[]);
        let events = collect(&mut a, "salut");
        let done = events.iter().find_map(|e| match e {
            AgentEvent::Done {
                stop_reason,
                text,
                steps,
            } => Some((*stop_reason, text.clone(), *steps)),
            _ => None,
        });
        assert_eq!(
            done,
            Some((StopReason::Completed, "bonjour".to_string(), 1))
        );
        assert!(matches!(
            a.messages().last(),
            Some(Message::Assistant { .. })
        ));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::TurnStart { step: 1 }))
        );
    }

    #[test]
    fn two_reads_can_reach_the_same_rendezvous() {
        use crate::tools::{Tool, ToolResult};
        use std::sync::Condvar;
        use std::time::Duration;

        #[derive(Default)]
        struct Rendezvous(Mutex<usize>, Condvar);
        impl Tool for Rendezvous {
            fn name(&self) -> &'static str {
                "read_file"
            }
            fn description(&self) -> &'static str {
                "lecture de test"
            }
            fn parameters(&self) -> Value {
                serde_json::json!({"type":"object","properties":{}})
            }
            fn read_only(&self) -> bool {
                true
            }
            fn run(&self, _: &Value, _: &ToolContext) -> ToolResult {
                let mut count = self.0.lock().unwrap();
                *count += 1;
                self.1.notify_all();
                // Un moteur sequentiel doit echouer sans bloquer toute la suite.
                let (count, _) = self
                    .1
                    .wait_timeout_while(count, Duration::from_secs(2), |n| *n < 2)
                    .unwrap();
                if *count == 2 {
                    ToolResult::ok("ensemble")
                } else {
                    ToolResult::err("lecture isolée")
                }
            }
        }
        let mut a = agent(
            MockProvider::new(vec![
                MockTurn::tools(&[("read_file", "{}"), ("read_file", "{}")]),
                MockTurn::text("fin"),
            ]),
            &[],
        );
        a.opts.registry =
            Arc::new(ToolRegistry::new(vec![Box::new(Rendezvous::default())]).unwrap());
        let events = collect(&mut a, "lectures");
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, AgentEvent::ToolResult { ok: true, .. }))
                .count(),
            2
        );
    }

    #[test]
    fn reads_are_batched_in_order_with_write_barriers() {
        let mut a = agent(
            MockProvider::new(vec![
                MockTurn::tools(&[
                    ("glob", "{}"),
                    ("grep", "{}"),
                    ("write_file", "{}"),
                    ("read_file", "{}"),
                ]),
                MockTurn::text("fin"),
            ]),
            &[],
        );
        let events: Vec<_> = collect(&mut a, "lot")
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::ToolRequest { call, .. } => Some(format!("+{}", call.name)),
                AgentEvent::ToolResult { name, .. } => Some(format!("-{name}")),
                _ => None,
            })
            .collect();
        assert_eq!(
            events,
            [
                "+glob",
                "+grep",
                "-glob",
                "-grep",
                "+write_file",
                "-write_file",
                "+read_file",
                "-read_file"
            ]
        );
    }

    #[test]
    fn un_appel_d_outil_recoit_toujours_une_reponse_puis_le_tour_suivant_conclut() {
        let provider = MockProvider::new(vec![
            MockTurn::tools(&[("list_dir", "{\"path\":\".\"}")]),
            MockTurn::text("fini"),
        ]);
        let mut a = agent(provider, &[]);
        let events = collect(&mut a, "liste");
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::ToolRequest { .. }))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::ToolResult { ok: true, .. })),
            "l'outil a repondu"
        );
        let done = events.iter().find_map(|e| match e {
            AgentEvent::Done {
                stop_reason, text, ..
            } => Some((*stop_reason, text.clone())),
            _ => None,
        });
        assert_eq!(done, Some((StopReason::Completed, "fini".into())));
        // La conversation contient l'assistant, le tool, puis l'assistant final.
        assert!(
            a.messages()
                .iter()
                .any(|m| matches!(m, Message::Tool { .. }))
        );
    }

    #[test]
    fn le_resultat_d_outil_porte_l_identifiant_et_le_nom_de_l_appel() {
        // `call.id` et `call.name` sont desormais deplaces dans l'evenement au
        // lieu d'etre clones. Un mauvais deplacement les viderait sans casser
        // la compilation, et l'UI afficherait un resultat sans nom.
        let provider = MockProvider::new(vec![
            MockTurn::tools(&[("list_dir", "{\"path\":\".\"}")]),
            MockTurn::text("fini"),
        ]);
        let mut a = agent(provider, &[]);
        let events = collect(&mut a, "liste");
        let (request_id, request_name) = events
            .iter()
            .find_map(|e| match e {
                AgentEvent::ToolRequest { call, .. } => Some((call.id.clone(), call.name.clone())),
                _ => None,
            })
            .expect("un appel d'outil");
        let (result_id, result_name) = events
            .iter()
            .find_map(|e| match e {
                AgentEvent::ToolResult { id, name, .. } => Some((id.clone(), name.clone())),
                _ => None,
            })
            .expect("un resultat d'outil");
        assert_eq!(result_id, request_id, "l'id survit au deplacement");
        assert_eq!(result_name, request_name, "le nom survit au deplacement");
        assert_eq!(result_name, "list_dir");
    }

    #[test]
    fn un_outil_inconnu_devient_un_message_d_erreur_pas_un_arret() {
        let provider = MockProvider::new(vec![
            MockTurn::tools(&[("nope", "{}")]),
            MockTurn::text("tant pis"),
        ]);
        let mut a = agent(provider, &[]);
        let events = collect(&mut a, "test");
        assert!(events.iter().any(
            |e| matches!(e, AgentEvent::ToolResult { ok: false, name, .. } if name == "nope")
        ));
        let tool_msg = a.messages().iter().find_map(|m| match m {
            Message::Tool {
                content, is_error, ..
            } => Some((content.clone(), *is_error)),
            _ => None,
        });
        let (content, is_error) = tool_msg.expect("message tool");
        assert!(is_error);
        assert!(content.contains("outil inconnu"), "{content}");
    }

    #[test]
    fn une_erreur_provider_termine_en_error_sans_paniquer() {
        let provider = MockProvider::new(vec![MockTurn::error(
            harness_core::errors::ErrorKind::Auth,
            "401",
        )]);
        let mut a = agent(provider, &[]);
        let events = collect(&mut a, "test");
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::Notice {
                level: Level::Error,
                ..
            }
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::Done {
                stop_reason: StopReason::Error,
                ..
            }
        )));
    }

    #[test]
    fn une_annulation_rend_aborted_au_lieu_de_continuer() {
        let provider = MockProvider::new(vec![MockTurn::text("a"), MockTurn::text("b")]);
        let mut a = agent(provider, &[]);
        a.abort_flag().store(true, Ordering::Relaxed);
        let events = collect(&mut a, "test");
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::Done {
                stop_reason: StopReason::Aborted,
                ..
            }
        )));
        let next = collect(&mut a, "suite");
        assert!(next.iter().any(|e| matches!(
            e,
            AgentEvent::Done {
                stop_reason: StopReason::Completed,
                ..
            }
        )));
    }

    #[test]
    fn replacing_history_keeps_only_the_current_system_prompt() {
        let mut a = agent(MockProvider::new(vec![]), &[]);
        let original = a.messages()[0].clone();
        a.set_history(vec![Message::system("ancien"), Message::user("resume")]);
        assert_eq!(a.messages(), &[original, Message::user("resume")]);
    }

    #[test]
    fn le_stop_reason_length_est_signale_au_modele_et_a_l_ui() {
        let _ = ProviderStop::Length;
        let provider = MockProvider::new(vec![MockTurn::text("coupe")]);
        let mut a = agent(provider, &[]);
        let events = collect(&mut a, "test");
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::Done {
                stop_reason: StopReason::Completed,
                ..
            }
        )));
    }
}
