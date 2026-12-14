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
    Mock,
}

impl ProviderId {
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "ollama" => Some(Self::Ollama),
            "openai" => Some(Self::OpenAI),
            "mock" => Some(Self::Mock),
            _ => None,
        }
    }
}

/// Configuration d'un provider, telle qu'elle sort de l'environnement.
#[derive(Debug, Clone, Default)]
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
            Self::Mock => "mock",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::Ollama => "qwen3.5:9b-q4_K_M",
            Self::OpenAI => "gpt-4o-mini",
            Self::Mock => "mock-1",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::Ollama => "http://localhost:11434",
            Self::OpenAI => "https://api.openai.com/v1",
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
        ProviderId::OpenAI => {
            let mut provider = OpenAIProvider::new(base_url).with_model(model);
            if let Some(key) = cfg.api_key.as_ref().filter(|k| !k.is_empty()) {
                provider = provider.with_api_key(key.clone());
            }
            if let Some(temperature) = cfg.temperature {
                provider = provider.with_temperature(temperature);
            }
            Box::new(provider)
        }
        ProviderId::Mock => Box::new(
            MockProvider::new(vec![MockTurn::text("(mock) provider pret.")]).with_model(model),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn un_provider_inconnu_retombe_sur_ollama_comme_cote_typescript() {
        assert_eq!(ProviderId::parse("OLLAMA"), Some(ProviderId::Ollama));
        assert_eq!(ProviderId::parse("mistral"), None);
    }
}
