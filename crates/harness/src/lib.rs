//! LE HARNESS — ce qui transforme un modele en agent.
//!
//! Ordre de lecture : `tools` (ce que l'agent sait faire), `permissions` (ce
//! qu'on le laisse faire), `context` + `tokens` (ce qu'il peut encore avaler),
//! `retry` (ce qui merite d'etre rejoue), `agent` (la boucle), `session` (la
//! memoire sur disque).

pub mod agent;
pub mod args;
pub mod compaction;
pub mod context;
pub mod permissions;
pub mod platform;
pub mod prompt;
pub mod retry;
pub mod session;
pub mod tokens;
pub mod tools;
pub mod validate;
pub mod workspace;

pub use agent::{Agent, AgentEvent, AgentOptions, Level, StopReason};
pub use args::{ParsedArgs, parse_tool_args};
pub use compaction::{CompactionResult, compact_history};
pub use context::{ContextOptions, ContextPlan, fit_context};
pub use permissions::{Decision, PermissionMode, Policy, authorize, danger_reason};
pub use prompt::{PromptOptions, build_system_prompt, load_agents_md};
pub use session::{SessionInfo, SessionMeta, SessionStore};
pub use tools::{Tool, ToolContext, ToolRegistry, ToolResult, default_tools};
pub use validate::validate_args;
