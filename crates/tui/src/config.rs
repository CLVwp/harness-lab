//! La configuration, lue une fois au demarrage (meme contrat que `src/config.ts`).
//!
//! Regle : tout se regle par variable d'environnement, rien par un fichier de
//! config a parser. Un harness qu'on peut lancer en trois mots n'a pas besoin
//! d'un format de plus.

use harness::permissions::{PermissionMode, Policy};
use harness_core::providers::{ProviderConfig, ProviderId};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct AppConfig {
    pub provider: ProviderConfig,
    pub cwd: PathBuf,
    pub session_dir: PathBuf,
    /// Plafond TOTAL : contexte envoye + sortie. Doit rester sous `num_ctx`.
    pub context_budget: u64,
    pub reserve_output: u64,
    pub max_steps: usize,
    pub max_output_tokens: Option<u32>,
    pub temperature: Option<f32>,
    pub mode: PermissionMode,
    pub session: Option<String>,
    /// false = aucune ecriture de session (`--no-session`).
    pub persist: bool,
    pub max_output_chars: usize,
}

fn env_string(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => Some(value.trim().to_string()),
        _ => None,
    }
}

fn env_number(name: &str, fallback: u64) -> u64 {
    match env_string(name).and_then(|v| v.parse::<u64>().ok()) {
        Some(value) if value > 0 => value,
        _ => fallback,
    }
}

fn env_flag(name: &str) -> Option<bool> {
    env_string(name).map(|value| {
        matches!(
            value.to_ascii_lowercase().as_str(),
            "1" | "true" | "on" | "yes"
        )
    })
}

impl AppConfig {
    // Deux racines peuvent partager HARNESS_SESSION_DIR. Le nom du journal
    // seul ne suffit donc pas pour autoriser une reprise.
    pub fn owns_session(&self, cwd: &str) -> bool {
        let path = std::path::Path::new(cwd);
        path == self.cwd
            || path.canonicalize().is_ok_and(|root| {
                root == self.cwd || self.cwd.canonicalize().is_ok_and(|cwd| cwd == root)
            })
    }

    pub fn validate_budget(&self) -> Result<(), String> {
        if self.context_budget.saturating_sub(self.reserve_output) < 1000 {
            return Err("budget insuffisant : prevoir la reserve de sortie + 1000 tokens".into());
        }
        if self.provider.id == ProviderId::Ollama
            && self
                .provider
                .num_ctx
                .is_some_and(|n| n <= self.context_budget)
        {
            return Err("OLLAMA_CONTEXT_LENGTH doit depasser le budget de contexte".into());
        }
        Ok(())
    }

    pub fn from_env(provider_override: Option<ProviderId>, cwd: Option<PathBuf>) -> Self {
        let id = provider_override
            .or_else(|| env_string("HARNESS_PROVIDER").and_then(|value| ProviderId::parse(&value)))
            .unwrap_or(ProviderId::Ollama);
        let cwd =
            cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let mut provider = Self::profile(id);
        provider.model = env_string("HARNESS_MODEL").or(provider.model);

        let session_dir = env_string("HARNESS_SESSION_DIR")
            .map_or_else(|| cwd.join(".harness").join("sessions"), PathBuf::from);

        Self {
            provider,
            cwd,
            session_dir,
            context_budget: env_number("HARNESS_CONTEXT_BUDGET", 30_000),
            reserve_output: env_number("HARNESS_RESERVE_OUTPUT", 4_096),
            // `try_from` plutot que `as` : la variable vient de l'environnement,
            // donc d'une valeur qu'on ne controle pas.
            max_steps: usize::try_from(env_number("HARNESS_MAX_STEPS", 20)).unwrap_or(20),
            max_output_tokens: env_string("HARNESS_MAX_OUTPUT_TOKENS").and_then(|v| v.parse().ok()),
            temperature: Some(0.2),
            mode: env_string("HARNESS_MODE")
                .and_then(|value| PermissionMode::parse(&value))
                .unwrap_or(PermissionMode::Accept),
            session: env_string("HARNESS_SESSION"),
            persist: true,
            max_output_chars: usize::try_from(env_number("HARNESS_MAX_OUTPUT_CHARS", 30_000))
                .unwrap_or(30_000),
        }
    }

    pub fn profile(id: ProviderId) -> ProviderConfig {
        let prefix = id.as_str().to_ascii_uppercase();
        ProviderConfig {
            id,
            model: env_string(&format!("{prefix}_MODEL")),
            base_url: env_string(&format!("{prefix}_BASE_URL")),
            api_key: env_string(&format!("{prefix}_API_KEY")),
            temperature: Some(0.2),
            think: env_flag("HARNESS_THINK"),
            num_ctx: env_string("OLLAMA_CONTEXT_LENGTH").and_then(|v| v.parse().ok()),
        }
    }

    pub fn model(&self) -> String {
        self.provider
            .model
            .clone()
            .unwrap_or_else(|| self.provider.id.default_model().to_string())
    }

    /// La politique vit dans un `Arc<Mutex<..>>` : `/mode` la change a chaud et
    /// l'agent la relit a chaque appel d'outil.
    pub fn policy(&self) -> Arc<Mutex<Policy>> {
        Arc::new(Mutex::new(Policy::new(self.mode)))
    }

    pub fn label(&self) -> String {
        format!("{}/{}", self.provider.id.as_str(), self.model())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_label_du_provider_suit_la_config() {
        let cfg = AppConfig {
            provider: ProviderConfig {
                id: ProviderId::Mock,
                model: None,
                ..Default::default()
            },
            cwd: PathBuf::from("."),
            session_dir: PathBuf::from(".harness/sessions"),
            context_budget: 30_000,
            reserve_output: 4_096,
            max_steps: 20,
            max_output_tokens: None,
            temperature: Some(0.2),
            mode: PermissionMode::Auto,
            session: None,
            persist: true,
            max_output_chars: 30_000,
        };
        assert_eq!(cfg.label(), "mock/mock-1");
        assert!(matches!(
            *cfg.policy().lock().expect("policy"),
            Policy { .. }
        ));
    }
}
