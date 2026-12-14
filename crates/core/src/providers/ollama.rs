//! Provider Ollama, ecrit a la main sur HTTP bloquant.
//!
//! Ce qu'il faut retenir du protocole Ollama :
//!  - POST {base}/api/chat, `stream: true` -> reponse en NDJSON (1 objet par ligne) ;
//!  - les tool calls arrivent COMPLETS et SANS identifiant (il faut les fabriquer) ;
//!  - `done: true` sur le dernier objet, avec les compteurs de tokens.
//!
//! Aucun SDK : ~150 lignes suffisent, et on voit tout.

use crate::errors::{ErrorKind, ProviderError, classify_http_error};
use crate::providers::http::post_streaming;
use crate::types::{
    ChatRequest, Emit, Message, Provider, ProviderEvent, StopReason, ToolSpec, Usage,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, Deserialize, Default)]
pub struct OllamaChunkMessage {
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub thinking: Option<String>,
    #[serde(default)]
    pub tool_calls: Vec<OllamaToolCall>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OllamaToolCall {
    pub function: OllamaFunction,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OllamaFunction {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct OllamaChunk {
    #[serde(default)]
    pub message: Option<OllamaChunkMessage>,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub done_reason: Option<String>,
    #[serde(default)]
    pub prompt_eval_count: u64,
    #[serde(default)]
    pub eval_count: u64,
}

/// Traduit un message interne vers le dialecte Ollama (fonction pure = testable).
pub fn to_ollama_messages(messages: &[Message]) -> Vec<Value> {
    messages
        .iter()
        .map(|message| match message {
            Message::Assistant { content, reasoning, tool_calls } => {
                let mut out = Map::new();
                out.insert("role".into(), json!("assistant"));
                out.insert("content".into(), json!(content));
                if let Some(reasoning) = reasoning.as_ref().filter(|r| !r.is_empty()) {
                    out.insert("thinking".into(), json!(reasoning));
                }
                if !tool_calls.is_empty() {
                    let calls: Vec<Value> = tool_calls
                        .iter()
                        .map(|call| {
                            json!({ "function": { "name": call.name, "arguments": safe_args(&call.args_json) } })
                        })
                        .collect();
                    out.insert("tool_calls".into(), Value::Array(calls));
                }
                Value::Object(out)
            }
            Message::Tool { content, name, .. } => json!({ "role": "tool", "content": content, "tool_name": name }),
            Message::System { content } => json!({ "role": "system", "content": content }),
            Message::User { content } => json!({ "role": "user", "content": content }),
        })
        .collect()
}

fn safe_args(args_json: &str) -> Value {
    match serde_json::from_str::<Value>(args_json) {
        Ok(value) if value.is_object() => value,
        _ => json!({}),
    }
}

fn map_done_reason(reason: Option<&str>) -> StopReason {
    match reason {
        Some("length") => StopReason::Length,
        Some("stop") => StopReason::Stop,
        _ => StopReason::Unknown,
    }
}

/// Traduit un objet NDJSON en evenements normalises. Ollama livre les tool calls
/// d'un bloc : on les rejoue en trois evenements (start / delta / end) pour que
/// l'accumulateur soit identique a celui d'OpenAI.
pub fn ollama_events(
    chunk: &OllamaChunk,
    call_index: &mut usize,
    saw_tool_call: &mut bool,
) -> Vec<ProviderEvent> {
    let mut events = Vec::new();
    if let Some(message) = &chunk.message {
        if let Some(thinking) = message.thinking.as_ref().filter(|t| !t.is_empty()) {
            events.push(ProviderEvent::Reasoning {
                delta: thinking.clone(),
            });
        }
        if !message.content.is_empty() {
            events.push(ProviderEvent::Text {
                delta: message.content.clone(),
            });
        }
        for call in &message.tool_calls {
            let index = *call_index;
            *call_index += 1;
            *saw_tool_call = true;
            let args =
                serde_json::to_string(&call.function.arguments).unwrap_or_else(|_| "{}".into());
            events.push(ProviderEvent::ToolCallStart {
                index,
                id: format!("ollama_call_{index}"),
                name: call.function.name.clone(),
            });
            events.push(ProviderEvent::ToolCallDelta {
                index,
                args_delta: args,
            });
            events.push(ProviderEvent::ToolCallEnd { index });
        }
    }
    if chunk.done {
        let stop = if *saw_tool_call {
            StopReason::ToolCalls
        } else {
            map_done_reason(chunk.done_reason.as_deref())
        };
        events.push(ProviderEvent::Usage {
            usage: Usage {
                input_tokens: chunk.prompt_eval_count,
                output_tokens: chunk.eval_count,
            },
        });
        events.push(ProviderEvent::Done { stop_reason: stop });
    }
    events
}

fn to_tools(specs: &[ToolSpec]) -> Vec<Value> {
    specs
        .iter()
        .map(|spec| json!({ "type": "function", "function": { "name": spec.name, "description": spec.description, "parameters": spec.parameters } }))
        .collect()
}

pub struct OllamaProvider {
    base_url: String,
    model: String,
    temperature: Option<f32>,
    think: Option<bool>,
    num_ctx: Option<u64>,
    idle_timeout_ms: u64,
}

impl OllamaProvider {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            model: "qwen3.5:9b-q4_K_M".to_string(),
            temperature: None,
            think: None,
            num_ctx: None,
            idle_timeout_ms: 120_000,
        }
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = Some(temperature);
        self
    }

    pub fn with_think(mut self, think: bool) -> Self {
        self.think = Some(think);
        self
    }

    /// Fenetre REELLE allouee par Ollama (`options.num_ctx`). Par defaut Ollama
    /// sert 4096 meme si le modele annonce 256k : sans ca, toute requete
    /// au-dela de 4096 echoue.
    pub fn with_num_ctx(mut self, num_ctx: u64) -> Self {
        self.num_ctx = Some(num_ctx);
        self
    }
}

impl Provider for OllamaProvider {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn default_model(&self) -> &str {
        &self.model
    }

    fn chat(&self, req: &ChatRequest, emit: &mut Emit<'_>) -> Result<(), ProviderError> {
        let mut body = Map::new();
        body.insert(
            "model".into(),
            json!(if req.model.is_empty() {
                &self.model
            } else {
                &req.model
            }),
        );
        body.insert(
            "messages".into(),
            Value::Array(to_ollama_messages(&req.messages)),
        );
        body.insert("stream".into(), json!(true));
        if !req.tools.is_empty() {
            body.insert("tools".into(), Value::Array(to_tools(&req.tools)));
        }
        if let Some(think) = self.think {
            body.insert("think".into(), json!(think));
        }
        let mut options = Map::new();
        if let Some(temperature) = req.temperature.or(self.temperature) {
            options.insert("temperature".into(), json!(temperature));
        }
        if let Some(max) = req.max_output_tokens {
            options.insert("num_predict".into(), json!(max));
        }
        if let Some(num_ctx) = self.num_ctx {
            options.insert("num_ctx".into(), json!(num_ctx));
        }
        if !options.is_empty() {
            body.insert("options".into(), Value::Object(options));
        }

        let mut call_index = 0usize;
        let mut saw_tool_call = false;
        let mut done_emitted = false;
        let mut on_line = |line: &str| -> Result<bool, ProviderError> {
            // Ligne partielle ou bruit : on ignore, comme le TS.
            let Ok(chunk) = serde_json::from_str::<OllamaChunk>(line) else {
                return Ok(true);
            };
            for event in ollama_events(&chunk, &mut call_index, &mut saw_tool_call) {
                if chunk.done && matches!(event, ProviderEvent::Done { .. }) {
                    done_emitted = true;
                }
                if emit(event).is_break() {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        post_streaming(
            &format!("{}/api/chat", self.base_url),
            &Value::Object(body),
            self.idle_timeout_ms,
            &mut on_line,
        )?;

        // Ollama n'envoie pas toujours le chunk final quand il y a des tool calls.
        if saw_tool_call && !done_emitted {
            let _ = emit(ProviderEvent::Done {
                stop_reason: StopReason::ToolCalls,
            });
        }
        Ok(())
    }
}

/// Noms de modeles lus dans `GET /api/tags` (`models[].name`, ou `model`).
pub fn parse_models(value: &Value) -> Vec<String> {
    let mut models = Vec::new();
    let Some(items) = value.get("models").and_then(Value::as_array) else {
        return models;
    };
    for item in items {
        if let Some(name) = item
            .get("name")
            .or_else(|| item.get("model"))
            .and_then(Value::as_str)
        {
            models.push(name.to_string());
        }
    }
    models.sort();
    models.dedup();
    models
}

/// Modeles installes sur le serveur Ollama (`GET /api/tags`).
pub fn list_models(base_url: &str) -> Result<Vec<String>, ProviderError> {
    let value = crate::providers::http::get_json(
        &format!("{}/api/tags", base_url.trim_end_matches('/')),
        &[],
        10_000,
    )?;
    Ok(parse_models(&value))
}

/// Erreur de transport : on la classe comme `network` (reessayable).
pub fn network_error(message: impl Into<String>) -> ProviderError {
    ProviderError::new(message, ErrorKind::Network)
}

/// Statut HTTP -> erreur classifiee (reutilise par openai.rs).
pub fn http_error(status: u16, body: &str) -> ProviderError {
    classify_http_error(status, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ToolCall;

    #[test]
    fn les_messages_internes_sont_traduits_au_dialecte_ollama() {
        let messages = vec![
            Message::system("sys"),
            Message::user("q"),
            Message::assistant_with(
                Some("je reflechis".into()),
                "je lis",
                vec![ToolCall {
                    id: "c1".into(),
                    name: "read_file".into(),
                    args_json: "{\"path\":\"a.rs\"}".into(),
                }],
            ),
            Message::tool("c1", "read_file", "contenu", false),
        ];
        let out = to_ollama_messages(&messages);
        assert_eq!(out[0]["role"], "system");
        assert_eq!(out[2]["thinking"], "je reflechis");
        assert_eq!(out[2]["tool_calls"][0]["function"]["name"], "read_file");
        assert_eq!(
            out[2]["tool_calls"][0]["function"]["arguments"]["path"],
            "a.rs"
        );
        assert_eq!(out[3]["role"], "tool");
        assert_eq!(out[3]["tool_name"], "read_file", "Ollama attend tool_name");
    }

    #[test]
    fn un_chunk_de_texte_puis_un_chunk_final_donnent_le_flux_attendu() {
        let mut index = 0;
        let mut saw = false;
        let first: OllamaChunk =
            serde_json::from_str(r#"{"message":{"content":"bonjour","thinking":"hmm"}}"#)
                .expect("chunk");
        let events = ollama_events(&first, &mut index, &mut saw);
        assert_eq!(
            events,
            vec![
                ProviderEvent::Reasoning {
                    delta: "hmm".into()
                },
                ProviderEvent::Text {
                    delta: "bonjour".into()
                }
            ],
            "thinking avant le texte"
        );

        let last: OllamaChunk = serde_json::from_str(
            r#"{"done":true,"done_reason":"stop","prompt_eval_count":12,"eval_count":5}"#,
        )
        .expect("chunk");
        let events = ollama_events(&last, &mut index, &mut saw);
        assert!(matches!(events[0], ProviderEvent::Usage { usage } if usage.input_tokens == 12));
        assert_eq!(
            events[1],
            ProviderEvent::Done {
                stop_reason: StopReason::Stop
            }
        );
    }

    #[test]
    fn les_tool_calls_d_un_bloc_sont_rejoues_en_trois_evenements_numerotes() {
        let mut index = 0;
        let mut saw = false;
        let chunk: OllamaChunk = serde_json::from_str(
            r#"{"message":{"tool_calls":[{"function":{"name":"grep","arguments":{"pattern":"x"}}},{"function":{"name":"glob","arguments":{}}}]}}"#,
        )
        .expect("chunk");
        let events = ollama_events(&chunk, &mut index, &mut saw);
        assert!(saw);
        assert_eq!(index, 2, "deux appels numerotes");
        assert!(
            matches!(&events[0], ProviderEvent::ToolCallStart { index: 0, id, name } if id == "ollama_call_0" && name == "grep")
        );
        assert!(
            matches!(&events[1], ProviderEvent::ToolCallDelta { index: 0, args_delta } if args_delta.contains("pattern"))
        );
        assert!(matches!(
            &events[3],
            ProviderEvent::ToolCallStart { index: 1, .. }
        ));
        assert!(matches!(
            &events[5],
            ProviderEvent::ToolCallEnd { index: 1 }
        ));
    }

    #[test]
    fn done_avec_des_tool_calls_force_le_stop_reason() {
        let mut index = 0;
        let mut saw = true; // un appel a deja ete vu
        let chunk: OllamaChunk =
            serde_json::from_str(r#"{"done":true,"done_reason":"stop"}"#).expect("chunk");
        let events = ollama_events(&chunk, &mut index, &mut saw);
        assert_eq!(
            events[1],
            ProviderEvent::Done {
                stop_reason: StopReason::ToolCalls
            }
        );
    }

    #[test]
    fn les_modeles_installes_sont_lus_dans_models_name() {
        let value = serde_json::json!({
            "models": [
                {"name": "qwen3.5:9b", "size": 1},
                {"name": "llama3:latest"},
                {"name": "qwen3.5:9b"}
            ]
        });
        assert_eq!(parse_models(&value), vec!["llama3:latest", "qwen3.5:9b"]);
        assert!(parse_models(&serde_json::json!({"error": "boom"})).is_empty());
    }
}
