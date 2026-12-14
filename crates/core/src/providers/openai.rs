//! Provider "compatible OpenAI" (SSE) : OpenAI, Mistral, Groq, vLLM, LM Studio,
//! et meme Ollama via `/v1`. Ecrire ce provider une fois = porter le harness
//! partout, seul `base_url` change.
//!
//! Differences avec Ollama, a bien voir :
//!  - streaming SSE (`data: {...}` + sentinelle `data: [DONE]`), pas du NDJSON ;
//!  - les tool calls arrivent en DELTAS indexes, et les arguments sont une
//!    CHAINE JSON qui se construit morceau par morceau ;
//!  - les tool calls ont un vrai `id` (qu'il faut propager dans le message tool).

use crate::errors::{ErrorKind, ProviderError};
use crate::types::{
    ChatRequest, Emit, Message, Provider, ProviderEvent, StopReason, ToolSpec, Usage,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize, Default)]
struct OpenAIToolCall {
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<OpenAIFunction>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct OpenAIFunction {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct OpenAIDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<OpenAIToolCall>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct OpenAIChoice {
    #[serde(default)]
    delta: OpenAIDelta,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct OpenAIUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct OpenAIChunk {
    #[serde(default)]
    choices: Vec<OpenAIChoice>,
    #[serde(default)]
    usage: Option<OpenAIUsage>,
}

/// Traduit un message interne vers le dialecte OpenAI (fonction pure).
pub fn to_openai_messages(messages: &[Message]) -> Vec<Value> {
    messages
        .iter()
        .map(|message| match message {
            Message::Assistant {
                content,
                tool_calls,
                ..
            } => {
                let mut out = Map::new();
                out.insert("role".into(), json!("assistant"));
                out.insert("content".into(), json!(content));
                if !tool_calls.is_empty() {
                    let calls: Vec<Value> = tool_calls
                        .iter()
                        .map(|call| {
                            json!({
                                "id": call.id,
                                "type": "function",
                                "function": { "name": call.name, "arguments": call.args_json }
                            })
                        })
                        .collect();
                    out.insert("tool_calls".into(), Value::Array(calls));
                }
                Value::Object(out)
            }
            // Le lien se fait par `tool_call_id` uniquement : le nom n'interesse
            // pas l'API, mais on le garde cote interne pour les logs.
            Message::Tool {
                tool_call_id,
                content,
                ..
            } => {
                json!({ "role": "tool", "tool_call_id": tool_call_id, "content": content })
            }
            Message::System { content } => json!({ "role": "system", "content": content }),
            Message::User { content } => json!({ "role": "user", "content": content }),
        })
        .collect()
}

fn map_finish_reason(reason: Option<&str>) -> StopReason {
    match reason {
        Some("length") => StopReason::Length,
        Some("tool_calls") => StopReason::ToolCalls,
        Some("stop") => StopReason::Stop,
        _ => StopReason::Unknown,
    }
}

/// Etat du flux, porte par l'appelant (aucun etat global).
#[derive(Debug, Default)]
pub struct OpenAIMachinery {
    /// Index des tool calls deja annonces, avec leur id.
    started: BTreeMap<usize, String>,
    stop_reason: StopReason,
}

impl OpenAIMachinery {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stop_reason(&self) -> StopReason {
        self.stop_reason
    }

    /// Traduit UNE ligne SSE en evenements normalises.
    ///
    /// Renvoie `Some(events)` quand c'est une ligne `data:`, `None` quand la
    /// ligne est du bruit (commentaire SSE, `event:`, ligne vide). La sentinelle
    /// `[DONE]` renvoie `None` et positionne `done` : le provider emet alors son
    /// `Done` final une seule fois.
    pub fn line(&mut self, raw: &str) -> (Vec<ProviderEvent>, bool) {
        let Some(payload) = raw.strip_prefix("data:") else {
            return (Vec::new(), false);
        };
        let payload = payload.trim();
        if payload.is_empty() {
            return (Vec::new(), false);
        }
        if payload == "[DONE]" {
            return (Vec::new(), true);
        }
        let Ok(chunk) = serde_json::from_str::<OpenAIChunk>(payload) else {
            // Un chunk casse ne doit pas tuer la reponse : les APIs ouvertes en
            // emettent parfois (keep-alive mal forme).
            return (Vec::new(), false);
        };

        let mut events = Vec::new();
        if let Some(usage) = &chunk.usage {
            events.push(ProviderEvent::Usage {
                usage: Usage {
                    input_tokens: usage.prompt_tokens,
                    output_tokens: usage.completion_tokens,
                },
            });
        }

        let Some(choice) = chunk.choices.first() else {
            return (events, false);
        };

        if let Some(text) = choice
            .delta
            .reasoning_content
            .as_ref()
            .filter(|t| !t.is_empty())
        {
            events.push(ProviderEvent::Reasoning {
                delta: text.clone(),
            });
        }
        if let Some(text) = choice.delta.content.as_ref().filter(|t| !t.is_empty()) {
            events.push(ProviderEvent::Text {
                delta: text.clone(),
            });
        }

        for (position, call) in choice.delta.tool_calls.iter().enumerate() {
            let index = call.index.unwrap_or(position);
            if let std::collections::btree_map::Entry::Vacant(e) = self.started.entry(index) {
                let id = call.id.clone().unwrap_or_else(|| format!("call_{index}"));
                let name = call
                    .function
                    .as_ref()
                    .and_then(|f| f.name.clone())
                    .unwrap_or_else(|| "unknown_tool".into());
                e.insert(id.clone());
                events.push(ProviderEvent::ToolCallStart { index, id, name });
            }
            if let Some(args) = call
                .function
                .as_ref()
                .and_then(|f| f.arguments.as_ref())
                .filter(|a| !a.is_empty())
            {
                events.push(ProviderEvent::ToolCallDelta {
                    index,
                    args_delta: args.clone(),
                });
            }
        }

        if let Some(reason) = choice.finish_reason.as_deref().filter(|r| !r.is_empty()) {
            self.stop_reason = map_finish_reason(Some(reason));
            for index in std::mem::take(&mut self.started).into_keys() {
                events.push(ProviderEvent::ToolCallEnd { index });
            }
        }

        (events, false)
    }
}

pub struct OpenAIProvider {
    pub(super) profile: super::ProviderId,
    base_url: String,
    model: String,
    api_key: Option<String>,
    temperature: Option<f32>,
    headers: Vec<(String, String)>,
    idle_timeout_ms: u64,
}

impl OpenAIProvider {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            profile: super::ProviderId::OpenAI,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            model: "gpt-4o-mini".into(),
            api_key: None,
            temperature: None,
            headers: Vec::new(),
            idle_timeout_ms: 120_000,
        }
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = Some(temperature);
        self
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn with_idle_timeout(mut self, ms: u64) -> Self {
        self.idle_timeout_ms = ms;
        self
    }
}

impl Provider for OpenAIProvider {
    fn id(&self) -> &'static str {
        self.profile.as_str()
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
            Value::Array(to_openai_messages(&req.messages)),
        );
        body.insert("stream".into(), json!(true));
        // Sans ca, l'usage n'est jamais transmis en streaming.
        if self.profile != super::ProviderId::Mistral {
            body.insert("stream_options".into(), json!({ "include_usage": true }));
        }
        // Ces profils exigent sinon de rejouer le raisonnement entre appels.
        if matches!(
            self.profile,
            super::ProviderId::DeepSeek | super::ProviderId::Zai
        ) {
            body.insert("thinking".into(), json!({"type":"disabled"}));
        }
        if !req.tools.is_empty() {
            let tools: Vec<Value> = req.tools.iter().map(to_tool).collect();
            body.insert("tools".into(), Value::Array(tools));
        }
        if let Some(temperature) = req.temperature.or(self.temperature) {
            body.insert("temperature".into(), json!(temperature));
        }
        if let Some(max) = req.max_output_tokens {
            body.insert("max_tokens".into(), json!(max));
        }

        // `post_streaming` n'expose pas encore les en-tetes libres : on garde la
        // cle API en query n'est PAS une option, donc on passe par un client
        // dedie quand il y a des en-tetes. Voir `post_streaming_with_headers`.
        let mut machinery = OpenAIMachinery::new();
        let mut cancelled = false;
        let mut on_line = |line: &str| -> Result<bool, ProviderError> {
            let (events, done) = machinery.line(line);
            for event in events {
                if emit(event).is_break() {
                    cancelled = true;
                    return Ok(false);
                }
            }
            if done {
                cancelled = true;
                return Ok(false);
            }
            Ok(true)
        };

        let headers = self.request_headers();
        post_streaming_with_headers(
            &format!("{}/chat/completions", self.base_url),
            &Value::Object(body),
            &headers,
            self.idle_timeout_ms,
            &mut on_line,
        )?;

        // `Done` est emis une seule fois, meme si le flux a ete coupe net.
        let _ = cancelled;
        let _ = emit(ProviderEvent::Done {
            stop_reason: machinery.stop_reason(),
        });
        Ok(())
    }
}

impl OpenAIProvider {
    fn request_headers(&self) -> Vec<(String, String)> {
        let mut headers = self.headers.clone();
        if let Some(key) = &self.api_key {
            headers.push(("authorization".into(), format!("Bearer {key}")));
        }
        headers
    }
}

fn to_tool(spec: &ToolSpec) -> Value {
    json!({
        "type": "function",
        "function": { "name": spec.name, "description": spec.description, "parameters": spec.parameters }
    })
}

/// Variante de `post_streaming` avec en-tetes libres (cle API, betises d'org).
pub fn post_streaming_with_headers(
    url: &str,
    body: &Value,
    headers: &[(String, String)],
    idle_timeout_ms: u64,
    on_line: &mut dyn FnMut(&str) -> Result<bool, ProviderError>,
) -> Result<(), ProviderError> {
    crate::providers::http::post_streaming_with(url, body, headers, idle_timeout_ms, on_line)
}

/// Noms de modeles lus dans une reponse `GET /models`. La spec OpenAI renvoie
/// `data[].id` ; certains compatibles repondent `models[].id` ou `name`.
pub fn parse_models(value: &Value) -> Vec<String> {
    let mut models = Vec::new();
    for key in ["data", "models"] {
        let Some(items) = value.get(key).and_then(Value::as_array) else {
            continue;
        };
        for item in items {
            if let Some(name) = item
                .get("id")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
            {
                models.push(name.to_string());
            }
        }
    }
    models.sort();
    models.dedup();
    models
}

/// Modeles annonces par une API compatible OpenAI (`GET /models`).
pub fn list_models(base_url: &str, api_key: Option<&str>) -> Result<Vec<String>, ProviderError> {
    let mut headers = Vec::new();
    if let Some(key) = api_key.filter(|key| !key.is_empty()) {
        headers.push(("authorization".to_string(), format!("Bearer {key}")));
    }
    let value = crate::providers::http::get_json(
        &format!("{}/models", base_url.trim_end_matches('/')),
        &headers,
        10_000,
    )?;
    Ok(parse_models(&value))
}

/// Erreur de transport : classe `network` (reessayable par le harness).
pub fn network_error(message: impl Into<String>) -> ProviderError {
    ProviderError::new(message, ErrorKind::Network)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn les_messages_internes_sont_traduits_au_dialecte_openai() {
        let messages = vec![
            Message::system("tu es un agent"),
            Message::user("lis a.rs"),
            Message::assistant_with(
                None,
                "",
                vec![crate::types::ToolCall {
                    id: "call_0".into(),
                    name: "read_file".into(),
                    args_json: r#"{"path":"a.rs"}"#.into(),
                }],
            ),
            Message::tool("call_0", "read_file", "contenu", false),
        ];
        let out = to_openai_messages(&messages);
        assert_eq!(out[0]["role"], "system");
        assert_eq!(out[2]["tool_calls"][0]["id"], "call_0");
        assert_eq!(
            out[2]["tool_calls"][0]["function"]["arguments"],
            r#"{"path":"a.rs"}"#
        );
        assert_eq!(out[3]["role"], "tool");
        assert_eq!(
            out[3]["tool_call_id"], "call_0",
            "le lien est l'id, pas le nom"
        );
        assert!(out[3].get("tool_name").is_none());
    }

    #[test]
    fn un_flux_sse_complet_donne_texte_puis_outil_puis_done() {
        let mut machinery = OpenAIMachinery::new();
        let mut events = Vec::new();
        let mut feed = |line: &str, machinery: &mut OpenAIMachinery| {
            let (chunk, _) = machinery.line(line);
            events.extend(chunk);
        };

        feed(
            r#"data: {"choices":[{"delta":{"reasoning_content":"je reflechis"}}]}"#,
            &mut machinery,
        );
        feed(
            r#"data: {"choices":[{"delta":{"content":"Bonjour"}}]}"#,
            &mut machinery,
        );
        feed(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_7","function":{"name":"grep","arguments":"{\"pat"}}]}}]}"#,
            &mut machinery,
        );
        feed(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"tern\":\"x\"}"}}]}}]}"#,
            &mut machinery,
        );
        feed(
            r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            &mut machinery,
        );

        assert_eq!(
            events[0],
            ProviderEvent::Reasoning {
                delta: "je reflechis".into()
            }
        );
        assert_eq!(
            events[1],
            ProviderEvent::Text {
                delta: "Bonjour".into()
            }
        );
        assert!(
            matches!(&events[2], ProviderEvent::ToolCallStart { index: 0, id, name } if id == "call_7" && name == "grep"),
            "{:?}",
            events[2]
        );
        assert!(
            matches!(&events[3], ProviderEvent::ToolCallDelta { index: 0, args_delta } if args_delta == "{\"pat")
        );
        assert_eq!(
            events[4],
            ProviderEvent::ToolCallDelta {
                index: 0,
                args_delta: "tern\":\"x\"}".into()
            }
        );
        assert_eq!(events[5], ProviderEvent::ToolCallEnd { index: 0 });
        assert_eq!(machinery.stop_reason(), StopReason::ToolCalls);
    }

    #[test]
    fn la_sentinelle_done_et_le_bruit_sse_sont_reconnus() {
        let mut machinery = OpenAIMachinery::new();
        assert_eq!(machinery.line(""), (Vec::new(), false));
        assert_eq!(machinery.line(": keep-alive"), (Vec::new(), false));
        assert_eq!(machinery.line("data: [DONE]"), (Vec::new(), true));
        // Un chunk casse est ignore, pas fatal.
        assert_eq!(machinery.line("data: {oups"), (Vec::new(), false));
    }

    #[test]
    fn l_usage_est_lu_meme_sans_choices() {
        let mut machinery = OpenAIMachinery::new();
        let (events, _) = machinery
            .line(r#"data: {"choices":[],"usage":{"prompt_tokens":42,"completion_tokens":7}}"#);
        assert_eq!(
            events,
            vec![ProviderEvent::Usage {
                usage: Usage {
                    input_tokens: 42,
                    output_tokens: 7
                }
            }]
        );
    }

    #[test]
    fn un_tool_call_sans_id_recoit_un_id_de_secours() {
        let mut machinery = OpenAIMachinery::new();
        let (events, _) = machinery.line(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":2,"function":{"name":"glob"}}]}}]}"#);
        assert!(
            matches!(&events[0], ProviderEvent::ToolCallStart { index: 2, id, .. } if id == "call_2")
        );
    }

    #[test]
    fn les_modeles_sont_lus_en_data_ou_models_sans_doublon() {
        let value = serde_json::json!({
            "data": [{"id": "gpt-4o"}, {"id": "b"}, {"id": "gpt-4o"}],
            "models": [{"name": "local"}]
        });
        assert_eq!(parse_models(&value), vec!["b", "gpt-4o", "local"]);
        assert!(parse_models(&serde_json::json!({})).is_empty());
    }
}
