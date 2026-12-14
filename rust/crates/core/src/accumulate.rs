//! Reassemblage du flux.
//!
//! Le provider emet des tool calls en morceaux ; le harness a besoin d'un tour
//! complet (texte + liste d'appels). L'accumulateur fait le pont, et il est
//! trivial a tester parce qu'il ne connait ni HTTP ni le disque.

use crate::types::{ProviderEvent, StopReason, ToolCall, Usage};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccumulatedTurn {
    pub content: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Usage,
    pub stop_reason: StopReason,
}

#[derive(Debug, Default)]
struct Partial {
    id: String,
    name: String,
    args: String,
}

#[derive(Debug, Default)]
pub struct Accumulator {
    content: String,
    reasoning: String,
    stop_reason: StopReason,
    usage: Usage,
    /// `BTreeMap` : les appels ressortent tries par index, comme ils ont ete
    /// annonces, meme si les deltas arrivent dans le desordre.
    calls: BTreeMap<usize, Partial>,
}

impl Accumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, event: ProviderEvent) {
        match event {
            ProviderEvent::Text { delta } => self.content.push_str(&delta),
            ProviderEvent::Reasoning { delta } => self.reasoning.push_str(&delta),
            ProviderEvent::ToolCallStart { index, id, name } => {
                self.calls.insert(
                    index,
                    Partial {
                        id,
                        name,
                        args: String::new(),
                    },
                );
            }
            ProviderEvent::ToolCallDelta { index, args_delta } => {
                if let Some(call) = self.calls.get_mut(&index) {
                    call.args.push_str(&args_delta);
                }
            }
            ProviderEvent::ToolCallEnd { .. } => {}
            ProviderEvent::Usage { usage } => self.usage = usage,
            ProviderEvent::Done { stop_reason } => self.stop_reason = stop_reason,
        }
    }

    pub fn result(&self) -> AccumulatedTurn {
        let tool_calls: Vec<ToolCall> = self
            .calls
            .iter()
            .map(|(index, call)| ToolCall {
                id: if call.id.is_empty() {
                    format!("call_{index}")
                } else {
                    call.id.clone()
                },
                name: call.name.clone(),
                args_json: {
                    let trimmed = call.args.trim();
                    if trimmed.is_empty() {
                        "{}".to_string()
                    } else {
                        trimmed.to_string()
                    }
                },
            })
            .collect();
        let stop_reason = if tool_calls.is_empty() {
            self.stop_reason
        } else {
            StopReason::ToolCalls
        };
        AccumulatedTurn {
            content: self.content.clone(),
            reasoning: self.reasoning.clone(),
            tool_calls,
            usage: self.usage,
            stop_reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn les_tool_calls_sont_reassembles_dans_l_ordre_des_index() {
        let mut acc = Accumulator::new();
        acc.push(ProviderEvent::Text {
            delta: "je ".into(),
        });
        acc.push(ProviderEvent::Text {
            delta: "lis".into(),
        });
        // Le modele annonce l'appel 1 AVANT l'appel 0 : l'ordre final doit
        // quand meme etre celui des index.
        acc.push(ProviderEvent::ToolCallStart {
            index: 1,
            id: "b".into(),
            name: "bash".into(),
        });
        acc.push(ProviderEvent::ToolCallStart {
            index: 0,
            id: "a".into(),
            name: "read_file".into(),
        });
        acc.push(ProviderEvent::ToolCallDelta {
            index: 0,
            args_delta: "{\"path\":".into(),
        });
        acc.push(ProviderEvent::ToolCallDelta {
            index: 0,
            args_delta: "\"x\"}".into(),
        });
        acc.push(ProviderEvent::ToolCallDelta {
            index: 1,
            args_delta: String::new(),
        });
        acc.push(ProviderEvent::ToolCallEnd { index: 0 });
        acc.push(ProviderEvent::Done {
            stop_reason: StopReason::Stop,
        });

        let turn = acc.result();
        assert_eq!(turn.content, "je lis");
        assert_eq!(turn.tool_calls.len(), 2);
        assert_eq!(turn.tool_calls[0].name, "read_file");
        assert_eq!(turn.tool_calls[0].args_json, "{\"path\":\"x\"}");
        assert_eq!(
            turn.tool_calls[1].args_json, "{}",
            "un appel sans argument reste du JSON valide"
        );
        assert_eq!(
            turn.stop_reason,
            StopReason::ToolCalls,
            "des appels d'outil imposent le stop reason"
        );
    }
}
