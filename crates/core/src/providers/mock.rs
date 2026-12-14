//! Provider "mock" — indispensable pour apprendre (et pour tester).
//!
//! Il joue un scenario scripte sans reseau ni modele : on peut donc observer
//! la boucle, la troncature de contexte, les retries ou les permissions de
//! facon deterministe. C'est aussi ce qui rend les tests possibles.

use crate::errors::{ErrorKind, ProviderError};
use crate::types::{ChatRequest, Emit, Provider, ProviderEvent, StopReason, Usage};
use std::ops::ControlFlow;
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub enum MockTurn {
    Text {
        text: String,
        reasoning: Option<String>,
        usage: Option<Usage>,
    },
    Tools {
        calls: Vec<(String, String)>,
        text: String,
    },
    Error {
        kind: ErrorKind,
        message: String,
    },
}

impl MockTurn {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            reasoning: None,
            usage: None,
        }
    }

    pub fn with_reasoning(text: impl Into<String>, reasoning: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            reasoning: Some(reasoning.into()),
            usage: None,
        }
    }

    pub fn tools(calls: &[(&str, &str)]) -> Self {
        Self::Tools {
            calls: calls
                .iter()
                .map(|(name, args)| ((*name).to_string(), (*args).to_string()))
                .collect(),
            text: String::new(),
        }
    }

    pub fn error(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self::Error {
            kind,
            message: message.into(),
        }
    }
}

/// Coupe un texte en petits morceaux pour simuler un vrai flux de tokens.
fn chunks(text: &str, size: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    chars
        .chunks(size.max(1))
        .map(|c| c.iter().collect())
        .collect()
}

pub struct MockProvider {
    turns: Vec<MockTurn>,
    fallback: Option<MockTurn>,
    model: String,
    delay: Option<std::time::Duration>,
    /// Le scenario avance a chaque appel : comme un vrai modele, il ne rejoue
    /// pas le meme tour indefiniment.
    cursor: Mutex<usize>,
    calls: Mutex<Vec<ChatRequest>>,
}

impl MockProvider {
    pub fn new(turns: Vec<MockTurn>) -> Self {
        Self {
            turns,
            fallback: None,
            model: "mock-1".to_string(),
            delay: None,
            cursor: Mutex::new(0),
            calls: Mutex::new(Vec::new()),
        }
    }

    pub fn with_delay(mut self, delay: std::time::Duration) -> Self {
        self.delay = Some(delay);
        self
    }

    // Un scenario de test reste fini. La demonstration interactive doit, elle,
    // pouvoir repondre a plusieurs etapes d'un meme workflow.
    pub(super) fn repeating(turn: MockTurn) -> Self {
        let mut provider = Self::new(Vec::new());
        provider.fallback = Some(turn);
        provider
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    /// Requetes recues : ce que les tests inspectent pour verifier ce que le
    /// harness a REELLEMENT envoye (contexte tronque, outils, etc.).
    pub fn calls(&self) -> Vec<ChatRequest> {
        self.calls.lock().expect("mutex empoisonne").clone()
    }

    pub fn remaining(&self) -> usize {
        let cursor = *self.cursor.lock().expect("mutex empoisonne");
        self.turns.len().saturating_sub(cursor)
    }

    fn emit_text(&self, emit: &mut Emit<'_>, text: &str) -> ControlFlow<()> {
        for piece in chunks(text, 12) {
            if let Some(delay) = self.delay {
                std::thread::sleep(delay);
            }
            if emit(ProviderEvent::Text { delta: piece }).is_break() {
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    }
}

impl Provider for MockProvider {
    fn id(&self) -> &'static str {
        "mock"
    }

    fn default_model(&self) -> &str {
        &self.model
    }

    fn chat(&self, req: &ChatRequest, emit: &mut Emit<'_>) -> Result<(), ProviderError> {
        self.calls
            .lock()
            .expect("mutex empoisonne")
            .push(req.clone());
        let turn = {
            let mut cursor = self.cursor.lock().expect("mutex empoisonne");
            let turn = self.turns.get(*cursor).or(self.fallback.as_ref()).cloned();
            *cursor += 1;
            turn
        };
        // Scenario epuise : un tour vide plutot qu'une panique, comme un vrai
        // modele qui n'a plus rien a dire.
        let Some(turn) = turn else {
            let _ = emit(ProviderEvent::Done {
                stop_reason: StopReason::Stop,
            });
            return Ok(());
        };

        match turn {
            MockTurn::Error { kind, message } => Err(ProviderError::new(message, kind)),
            MockTurn::Text {
                text,
                reasoning,
                usage,
            } => {
                if let Some(reasoning) = reasoning {
                    for piece in chunks(&reasoning, 12) {
                        if emit(ProviderEvent::Reasoning { delta: piece }).is_break() {
                            return Ok(());
                        }
                    }
                }
                if self.emit_text(emit, &text).is_break() {
                    return Ok(());
                }
                if let Some(usage) = usage {
                    let _ = emit(ProviderEvent::Usage { usage });
                }
                let _ = emit(ProviderEvent::Done {
                    stop_reason: StopReason::Stop,
                });
                Ok(())
            }
            MockTurn::Tools { calls, text } => {
                if self.emit_text(emit, &text).is_break() {
                    return Ok(());
                }
                for (index, (name, args)) in calls.iter().enumerate() {
                    let id = format!("call_{index}");
                    if emit(ProviderEvent::ToolCallStart {
                        index,
                        id,
                        name: name.clone(),
                    })
                    .is_break()
                    {
                        return Ok(());
                    }
                    // Les arguments arrivent en morceaux, comme en vrai.
                    for piece in chunks(args, 8) {
                        if emit(ProviderEvent::ToolCallDelta {
                            index,
                            args_delta: piece,
                        })
                        .is_break()
                        {
                            return Ok(());
                        }
                    }
                    if emit(ProviderEvent::ToolCallEnd { index }).is_break() {
                        return Ok(());
                    }
                }
                let _ = emit(ProviderEvent::Done {
                    stop_reason: StopReason::ToolCalls,
                });
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accumulate::Accumulator;
    use crate::types::Message;

    fn drain(provider: &MockProvider, req: &ChatRequest) -> Accumulator {
        let mut acc = Accumulator::new();
        let mut collect = |event: ProviderEvent| {
            acc.push(event);
            ControlFlow::Continue(())
        };
        provider
            .chat(req, &mut collect)
            .expect("le mock ne doit pas echouer");
        acc
    }

    #[test]
    fn le_mock_joue_le_scenario_et_le_contexte_envoye_est_inspectable() {
        let provider = MockProvider::new(vec![MockTurn::text("bonjour")]);
        let req = ChatRequest::new("mock-1", vec![Message::user("salut")]);
        let turn = drain(&provider, &req).result();

        assert_eq!(turn.content, "bonjour");
        assert_eq!(turn.stop_reason, StopReason::Stop);
        let calls = provider.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].messages.len(),
            1,
            "le harness a bien envoye un message"
        );
    }

    #[test]
    fn un_break_annule_le_flux_sans_erreur() {
        let provider = MockProvider::new(vec![MockTurn::text(
            "un texte assez long pour plusieurs morceaux",
        )]);
        let req = ChatRequest::new("mock-1", vec![]);
        let mut count = 0usize;
        let mut stop_after_one = |_: ProviderEvent| {
            count += 1;
            ControlFlow::Break(())
        };
        provider
            .chat(&req, &mut stop_after_one)
            .expect("une annulation n'est pas une erreur");
        assert_eq!(count, 1, "le provider s'arrete au premier refus");
    }

    #[test]
    fn un_tour_d_outils_produit_des_appels_complets() {
        let provider = MockProvider::new(vec![MockTurn::tools(&[(
            "read_file",
            "{\"path\":\"README.md\"}",
        )])]);
        let req = ChatRequest::new("mock-1", vec![]);
        let turn = drain(&provider, &req).result();
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].name, "read_file");
        assert_eq!(turn.tool_calls[0].args_json, "{\"path\":\"README.md\"}");
        assert_eq!(turn.stop_reason, StopReason::ToolCalls);
    }
}
