//! COUCHE 2 — Le vocabulaire interne du harness.
//!
//! Chaque provider (Ollama, OpenAI-compatible, mock) parle un dialecte
//! different. Le harness, lui, ne connait QUE ces types. Toute la traduction se
//! fait dans `providers` ; rien au-dessus ne sait d'ou vient le texte.
//!
//! Regle d'or : si un type d'ici laisse fuir une notion propre a un provider
//! (`prompt_eval_count`, `choices[0].delta`), c'est un bug de conception.

pub mod accumulate;
pub mod errors;
pub mod providers;
pub mod types;

pub use accumulate::{AccumulatedTurn, Accumulator};
pub use errors::{ErrorKind, ProviderError, classify_http_error};
pub use types::{
    ChatRequest, Message, Provider, ProviderEvent, Role, StopReason, ToolCall, ToolSpec, Usage,
};
