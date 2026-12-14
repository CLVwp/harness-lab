//! Les types du flux normalise.
//!
//! Difference avec la version TypeScript : le `Provider` ne renvoie pas un
//! generateur mais POUSSE les evenements dans un callback. En Rust, un trait
//! asynchrone rendrait tout le reste plus complique (runtime, boxed futures)
//! pour le meme resultat ; ici un `ControlFlow::Break` suffit a annuler.

use serde::{Deserialize, Serialize};
use std::ops::ControlFlow;

/// Role d'un message dans la conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// Un appel d'outil tel que produit le modele.
///
/// `args_json` reste du TEXTE brut : les modeles emettent parfois du JSON
/// casse, et on veut pouvoir le reparer ou renvoyer l'erreur au modele plutot
/// que paniquer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub args_json: String,
}

/// Un message de la conversation. Le role est dans la variante, pas dans un
/// champ : impossible de construire un message assistant sans contenu.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "lowercase")]
pub enum Message {
    System {
        content: String,
    },
    User {
        content: String,
    },
    Assistant {
        content: String,
        /// Bloc de reflexion ("thinking") si le modele en expose un.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
    },
    /// Resultat d'outil renvoye au modele. `tool_call_id` est le lien obligatoire
    /// avec l'appel : sans lui, la plupart des APIs rejettent la conversation.
    Tool {
        tool_call_id: String,
        name: String,
        content: String,
        #[serde(default)]
        is_error: bool,
    },
}

impl Message {
    pub fn system(content: impl Into<String>) -> Self {
        Self::System {
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self::User {
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self::Assistant {
            content: content.into(),
            reasoning: None,
            tool_calls: Vec::new(),
        }
    }

    pub fn assistant_with(
        reasoning: Option<String>,
        content: impl Into<String>,
        tool_calls: Vec<ToolCall>,
    ) -> Self {
        Self::Assistant {
            content: content.into(),
            reasoning,
            tool_calls,
        }
    }

    pub fn tool(
        tool_call_id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<String>,
        is_error: bool,
    ) -> Self {
        Self::Tool {
            tool_call_id: tool_call_id.into(),
            name: name.into(),
            content: content.into(),
            is_error,
        }
    }

    pub fn role(&self) -> Role {
        match self {
            Self::System { .. } => Role::System,
            Self::User { .. } => Role::User,
            Self::Assistant { .. } => Role::Assistant,
            Self::Tool { .. } => Role::Tool,
        }
    }

    pub fn content(&self) -> &str {
        match self {
            Self::System { content }
            | Self::User { content }
            | Self::Assistant { content, .. }
            | Self::Tool { content, .. } => content,
        }
    }

    pub fn tool_calls(&self) -> &[ToolCall] {
        match self {
            Self::Assistant { tool_calls, .. } => tool_calls,
            _ => &[],
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    #[default]
    Stop,
    Length,
    ToolCalls,
    Aborted,
    Unknown,
}

/// Le flux normalise.
///
/// Les tool calls arrivent en morceaux (start / delta / end) car c'est la
/// realite du streaming : les arguments JSON sont emis token par token, et les
/// modeles locaux les emettent souvent index par index sans ordre garanti.
/// Le harness les reassemble avec `Accumulator`.
#[derive(Debug, Clone, PartialEq)]
pub enum ProviderEvent {
    Text {
        delta: String,
    },
    Reasoning {
        delta: String,
    },
    ToolCallStart {
        index: usize,
        id: String,
        name: String,
    },
    ToolCallDelta {
        index: usize,
        args_delta: String,
    },
    ToolCallEnd {
        index: usize,
    },
    Usage {
        usage: Usage,
    },
    Done {
        stop_reason: StopReason,
    },
}

/// Schema JSON d'un outil, au format attendu par les deux APIs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    pub temperature: Option<f32>,
    pub max_output_tokens: Option<u32>,
}

impl ChatRequest {
    pub fn new(model: impl Into<String>, messages: Vec<Message>) -> Self {
        Self {
            model: model.into(),
            messages,
            tools: Vec::new(),
            temperature: None,
            max_output_tokens: None,
        }
    }
}

/// Ce que le provider appelle pour chaque evenement. `Break` = l'appelant a
/// annule (Ctrl+C) : le provider arrete le flux et rend la main sans erreur.
pub type Emit<'a> = dyn FnMut(ProviderEvent) -> ControlFlow<()> + 'a;

/// Le contrat que tout provider doit remplir. C'est LA couche d'abstraction.
pub trait Provider: Send + Sync {
    /// `&'static str` : un identifiant de provider est une constante de
    /// compilation, jamais une chaine construite a l'execution.
    fn id(&self) -> &'static str;
    fn default_model(&self) -> &str;
    fn chat(
        &self,
        req: &ChatRequest,
        emit: &mut Emit<'_>,
    ) -> Result<(), crate::errors::ProviderError>;
}
