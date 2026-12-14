//! Erreurs typees.
//!
//! Un harness qui traite toutes les erreurs pareil est un harness qui rame :
//! il reessaie les 401, abandonne sur un 429, et casse sur un contexte trop
//! long. La classification est la fondation de la couche robustesse.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    RateLimit,
    Server,
    Network,
    BadRequest,
    Auth,
    ContextOverflow,
    Timeout,
    Aborted,
    BadToolArgs,
    Unknown,
}

impl ErrorKind {
    /// Etiquette stable pour les logs et l'UI (`rate_limit`, `auth`...).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RateLimit => "rate_limit",
            Self::Server => "server",
            Self::Network => "network",
            Self::BadRequest => "bad_request",
            Self::Auth => "auth",
            Self::ContextOverflow => "context_overflow",
            Self::Timeout => "timeout",
            Self::Aborted => "aborted",
            Self::BadToolArgs => "bad_tool_args",
            Self::Unknown => "unknown",
        }
    }

    /// 429 et 5xx sont transitoires. 400/401/overflow ne le sont jamais :
    /// reessayer a l'identique ne peut que reproduire l'echec.
    pub fn retryable(self) -> bool {
        matches!(
            self,
            Self::RateLimit | Self::Server | Self::Network | Self::Timeout
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderError {
    pub message: String,
    pub kind: ErrorKind,
    pub status: Option<u16>,
    pub body: Option<String>,
}

impl ProviderError {
    pub fn new(message: impl Into<String>, kind: ErrorKind) -> Self {
        Self {
            message: message.into(),
            kind,
            status: None,
            body: None,
        }
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    pub fn with_body_snippet(mut self, body: &str) -> Self {
        self.body = Some(body.chars().take(400).collect());
        self
    }

    pub fn retryable(&self) -> bool {
        self.kind.retryable()
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.status {
            Some(status) => write!(f, "{} (HTTP {status})", self.message),
            None => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for ProviderError {}

/// Traduit un status HTTP + corps de reponse en erreur classifiee.
pub fn classify_http_error(status: u16, body: &str) -> ProviderError {
    // Les APIs signalent un depassement de contexte de facons tres variees.
    let overflow = [
        "context length",
        "context window",
        "too many tokens",
        "maximum context",
        "prompt is too long",
    ]
    .iter()
    .any(|needle| body.to_lowercase().contains(needle));
    if overflow {
        return ProviderError::new(
            format!("contexte trop long ({status})"),
            ErrorKind::ContextOverflow,
        )
        .with_status(status)
        .with_body_snippet(body);
    }
    let (kind, message) = match status {
        429 => (ErrorKind::RateLimit, "rate limit".to_string()),
        401 | 403 => (
            ErrorKind::Auth,
            format!("authentification refusee ({status})"),
        ),
        400 | 422 => (ErrorKind::BadRequest, format!("requete refusee ({status})")),
        s if (500..600).contains(&s) => (ErrorKind::Server, format!("erreur serveur ({s})")),
        _ => (ErrorKind::Unknown, format!("echec HTTP ({status})")),
    };
    ProviderError::new(message, kind)
        .with_status(status)
        .with_body_snippet(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_429_est_reessayable_un_401_jamais() {
        let rate = classify_http_error(429, "");
        assert_eq!(rate.kind, ErrorKind::RateLimit);
        assert!(rate.retryable(), "429 = transitoire");

        let auth = classify_http_error(401, "");
        assert_eq!(auth.kind, ErrorKind::Auth);
        assert!(
            !auth.retryable(),
            "reessayer un 401 ne peut que refaire 401"
        );
    }

    #[test]
    fn un_depassement_de_contexte_est_reconnu_avant_le_status() {
        let err = classify_http_error(
            400,
            "{\"error\":\"input is too long: maximum context length is 4096\"}",
        );
        assert_eq!(err.kind, ErrorKind::ContextOverflow);
        assert!(!err.retryable());
        assert_eq!(err.status, Some(400));
    }
}
