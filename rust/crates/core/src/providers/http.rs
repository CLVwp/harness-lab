//! Le seul endroit qui parle HTTP : un POST dont on lit la reponse ligne par
//! ligne, sans runtime async.
//!
//! Deux details qui comptent :
//!  - on decoupe sur les SAUTS DE LIGNE, pas sur les paquets TCP (une ligne peut
//!    arriver en deux morceaux, et deux lignes dans le meme paquet) ;
//!  - l'annulation (Ctrl+C) se fait entre deux lignes : on rend la main au
//!    callback, qui renvoie false, et on ferme la connexion en lachant la
//!    reponse.

use crate::errors::{ErrorKind, ProviderError};
use std::io::{BufRead, BufReader};
use std::time::Duration;

const USER_AGENT: &str = "harness-rs/0.1";

/// POST JSON, puis une callback par ligne non vide de la reponse.
/// La callback renvoie `false` pour interrompre (annulation).
pub fn post_streaming(
    url: &str,
    body: &serde_json::Value,
    idle_timeout_ms: u64,
    on_line: &mut dyn FnMut(&str) -> Result<bool, ProviderError>,
) -> Result<(), ProviderError> {
    post_streaming_with(url, body, &[], idle_timeout_ms, on_line)
}

/// Meme chose avec des en-tetes libres (cle API, en-tetes d'organisation).
pub fn post_streaming_with(
    url: &str,
    body: &serde_json::Value,
    headers: &[(String, String)],
    idle_timeout_ms: u64,
    on_line: &mut dyn FnMut(&str) -> Result<bool, ProviderError>,
) -> Result<(), ProviderError> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(USER_AGENT)
        // Timeout global : un provider muet ne doit pas figer la boucle.
        .timeout(Duration::from_millis(idle_timeout_ms.max(1000)))
        .build()
        .map_err(|error| ProviderError::new(format!("client HTTP: {error}"), ErrorKind::Unknown))?;

    let mut request = client
        .post(url)
        .header("content-type", "application/json")
        .body(serde_json::to_string(body).unwrap_or_default());
    for (name, value) in headers {
        request = request.header(name.as_str(), value.as_str());
    }
    let response = request.send().map_err(|error| {
        if error.is_timeout() {
            ProviderError::new(format!("delai depasse: {error}"), ErrorKind::Timeout)
        } else {
            ProviderError::new(format!("reseau: {error}"), ErrorKind::Network)
        }
    })?;

    let status = response.status();
    if !status.is_success() {
        let code = status.as_u16();
        let text = response.text().unwrap_or_default();
        return Err(crate::errors::classify_http_error(code, &text));
    }

    let mut reader = BufReader::new(response);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => return Ok(()),
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if !on_line(trimmed)? {
                    return Ok(());
                }
            }
            Err(error) => {
                return Err(ProviderError::new(
                    format!("flux interrompu: {error}"),
                    ErrorKind::Network,
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_url_invalide_devient_une_erreur_reseau_pas_une_panique() {
        let mut count = 0;
        let result = post_streaming(
            "http://127.0.0.1:1/api/chat",
            &serde_json::json!({}),
            300,
            &mut |_| {
                count += 1;
                Ok(true)
            },
        );
        assert!(result.is_err());
        assert_eq!(count, 0);
        let kind = result.expect_err("erreur").kind;
        assert!(
            matches!(kind, ErrorKind::Network | ErrorKind::Timeout),
            "{kind:?}"
        );
    }
}
