//! Fabrique de providers : "donne-moi un provider, je te donne le meme flux
//! normalise". Le reste du harness n'importe JAMAIS un provider directement.
//!
//! Trois implementations, un seul contrat : `mock` (tests, hors ligne),
//! `ollama` (NDJSON) et `openai` (SSE). Toutes passent par `http`, un POST
//! bloquant lu ligne par ligne : pas de runtime async, un thread suffit.

pub mod http;
pub mod mock;
pub mod ollama;
pub mod openai;

pub use mock::{MockProvider, MockTurn};
pub use ollama::OllamaProvider;
pub use openai::OpenAIProvider;

use crate::types::Provider;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProviderId {
    #[default]
    Ollama,
    OpenAI,
    Anthropic,
    DeepSeek,
    Mistral,
    Zai,
    Mock,
}

impl ProviderId {
    pub const ALL: [Self; 7] = [
        Self::Ollama,
        Self::OpenAI,
        Self::Anthropic,
        Self::DeepSeek,
        Self::Mistral,
        Self::Zai,
        Self::Mock,
    ];
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|id| id.as_str().eq_ignore_ascii_case(value))
    }
}

/// Configuration d'un provider, telle qu'elle sort de l'environnement.
#[derive(Clone, Default)]
pub struct ProviderConfig {
    pub id: ProviderId,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub temperature: Option<f32>,
    /// Modeles qui exposent un bloc de reflexion : forcer ou couper.
    pub think: Option<bool>,
    /// Ollama uniquement : fenetre REELLE allouee (`options.num_ctx`).
    pub num_ctx: Option<u64>,
}

impl ProviderId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::OpenAI => "openai",
            Self::Anthropic => "anthropic",
            Self::DeepSeek => "deepseek",
            Self::Mistral => "mistral",
            Self::Zai => "zai",
            Self::Mock => "mock",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::Ollama => "qwen3.5:9b-q4_K_M",
            Self::OpenAI => "gpt-4o-mini",
            Self::Anthropic => "claude-sonnet-4-6",
            Self::DeepSeek => "deepseek-v4-flash",
            Self::Mistral => "mistral-small-latest",
            Self::Zai => "glm-4.7",
            Self::Mock => "mock-1",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::Ollama => "http://localhost:11434",
            Self::OpenAI => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com/v1",
            Self::DeepSeek => "https://api.deepseek.com/v1",
            Self::Mistral => "https://api.mistral.ai/v1",
            Self::Zai => "https://api.z.ai/api/paas/v4",
            Self::Mock => "",
        }
    }
}

/// LA fabrique. Un seul endroit connait les trois constructeurs.
pub fn create_provider(cfg: &ProviderConfig) -> Box<dyn Provider> {
    let model = cfg
        .model
        .clone()
        .unwrap_or_else(|| cfg.id.default_model().to_string());
    let base_url = cfg
        .base_url
        .clone()
        .unwrap_or_else(|| cfg.id.default_base_url().to_string());
    match cfg.id {
        ProviderId::Ollama => {
            let mut provider = OllamaProvider::new(base_url).with_model(model);
            if let Some(temperature) = cfg.temperature {
                provider = provider.with_temperature(temperature);
            }
            if let Some(think) = cfg.think {
                provider = provider.with_think(think);
            }
            if let Some(num_ctx) = cfg.num_ctx {
                provider = provider.with_num_ctx(num_ctx);
            }
            Box::new(provider)
        }
        ProviderId::OpenAI
        | ProviderId::Anthropic
        | ProviderId::DeepSeek
        | ProviderId::Mistral
        | ProviderId::Zai => {
            let mut provider = OpenAIProvider::new(base_url).with_model(model);
            provider.profile = cfg.id;
            if let Some(key) = cfg.api_key.as_ref().filter(|k| !k.is_empty()) {
                provider = provider.with_api_key(key.clone());
            }
            if let Some(temperature) = cfg.temperature {
                provider = provider.with_temperature(temperature);
            }
            Box::new(provider)
        }
        ProviderId::Mock => Box::new(
            MockProvider::repeating(MockTurn::text("(mock) provider pret.")).with_model(model),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_keep_their_identity() {
        for id in ProviderId::ALL {
            assert_eq!(ProviderId::parse(id.as_str()), Some(id));
            let p = create_provider(&ProviderConfig {
                id,
                ..Default::default()
            });
            assert_eq!(p.id(), id.as_str());
            assert_eq!(p.default_model(), id.default_model());
        }
    }

    #[test]
    fn la_fabrique_rend_le_provider_demande_avec_le_bon_modele_par_defaut() {
        let ollama = create_provider(&ProviderConfig {
            id: ProviderId::Ollama,
            ..Default::default()
        });
        assert_eq!(ollama.id(), "ollama");
        assert_eq!(ollama.default_model(), "qwen3.5:9b-q4_K_M");

        let openai = create_provider(&ProviderConfig {
            id: ProviderId::OpenAI,
            model: Some("mistral-large".into()),
            ..Default::default()
        });
        assert_eq!(openai.id(), "openai");
        assert_eq!(openai.default_model(), "mistral-large");
    }

    #[test]
    fn unknown_profile_is_rejected() {
        assert_eq!(ProviderId::parse("OLLAMA"), Some(ProviderId::Ollama));
        assert_eq!(ProviderId::parse("unknown"), None);
    }
}
