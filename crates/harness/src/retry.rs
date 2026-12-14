//! Retry + backoff.
//!
//! Deux subtilites qu'on ne voit qu'en production :
//!
//! 1. Un flux ne se rejoue pas a moitie. Si des tokens sont deja partis au
//!    client, reessayer produirait un texte duplique. On ne retente donc QUE si
//!    l'echec survient avant le premier evenement (handshake, 429, 503).
//! 2. Le jitter n'est pas cosmetique : sans lui, 50 clients qui prennent un 429
//!    en meme temps repartent en meme temps et re-remplissent le seau.

use harness_core::errors::ProviderError;
use harness_core::types::{Emit, ProviderEvent};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct RetryOptions {
    pub attempts: u32,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
    /// Annulation (Ctrl+C) : on n'attend pas un backoff de 8 s pour rien.
    pub abort: Option<std::sync::Arc<AtomicBool>>,
}

impl Default for RetryOptions {
    fn default() -> Self {
        Self {
            attempts: 3,
            base_delay_ms: 500,
            max_delay_ms: 8000,
            abort: None,
        }
    }
}

/// Exponential backoff + full jitter : uniforme dans [0, min(cap, base*2^n)].
// `random` est un `f64` injectable (les tests passent 0.0 et 1.0), donc les
// conversions passent par un flottant. Elles sont bornees plus bas : `random`
// est clampe, et le resultat est ramene au plafond.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub fn backoff_delay(attempt: u32, base_delay_ms: u64, max_delay_ms: u64, random: f64) -> u64 {
    let ceiling =
        max_delay_ms.min(base_delay_ms.saturating_mul(1u64 << attempt.saturating_sub(1).min(20)));
    // On ne suppose pas que l'appelant est bien dans [0, 1) : sans ce clamp, un
    // `random` a 1.5 depasserait le plafond que la fonction promet de tenir.
    let scaled = (random.clamp(0.0, 1.0) * ceiling as f64).round();
    scaled.min(ceiling as f64) as u64
}

fn aborted(opts: &RetryOptions) -> bool {
    opts.abort
        .as_ref()
        .is_some_and(|flag| flag.load(Ordering::Relaxed))
}

fn sleep_abortable(ms: u64, opts: &RetryOptions) -> Result<(), ProviderError> {
    let step = Duration::from_millis(25);
    let mut left = Duration::from_millis(ms);
    while !left.is_zero() {
        if aborted(opts) {
            return Err(ProviderError::new(
                "retry annule",
                harness_core::errors::ErrorKind::Aborted,
            ));
        }
        let slice = left.min(step);
        std::thread::sleep(slice);
        left -= slice;
    }
    Ok(())
}

/// Rejoue `call` tant que l'erreur est reessayable et qu'on est sous `attempts`.
pub fn with_retry<T>(
    mut call: impl FnMut(u32) -> Result<T, ProviderError>,
    opts: &RetryOptions,
) -> Result<T, ProviderError> {
    let mut attempt = 1;
    loop {
        match call(attempt) {
            Ok(value) => return Ok(value),
            Err(error) => {
                if attempt >= opts.attempts || !error.retryable() || aborted(opts) {
                    return Err(error);
                }
                let delay = backoff_delay(attempt, opts.base_delay_ms, opts.max_delay_ms, 0.5);
                sleep_abortable(delay, opts)?;
                attempt += 1;
            }
        }
    }
}

/// Comme `with_retry`, mais pour un FLUX : on ne rejoue que si rien n'est
/// encore parti (`max_emitted_before_retry`, 0 par defaut).
pub fn stream_with_retry(
    mut open: impl FnMut(u32, &mut Emit<'_>) -> Result<(), ProviderError>,
    emit: &mut Emit<'_>,
    opts: &RetryOptions,
) -> Result<(), ProviderError> {
    let mut attempt = 1;
    loop {
        let mut emitted = 0usize;
        let result = {
            // Le compteur voit passer chaque evenement avant de le transmettre :
            // des qu'un seul est sorti, le flux ne peut plus etre rejoue.
            let mut counting = |event: ProviderEvent| {
                emitted += 1;
                emit(event)
            };
            open(attempt, &mut counting)
        };
        match result {
            Ok(()) => return Ok(()),
            Err(error) => {
                let can_retry =
                    attempt < opts.attempts && emitted == 0 && error.retryable() && !aborted(opts);
                if !can_retry {
                    return Err(error);
                }
                let delay = backoff_delay(attempt, opts.base_delay_ms, opts.max_delay_ms, 0.5);
                sleep_abortable(delay, opts)?;
                attempt += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_core::errors::ErrorKind;
    use std::ops::ControlFlow;

    fn fast() -> RetryOptions {
        RetryOptions {
            attempts: 3,
            base_delay_ms: 1,
            max_delay_ms: 2,
            abort: None,
        }
    }

    #[test]
    fn le_backoff_est_borne_et_plafonne() {
        assert_eq!(backoff_delay(1, 500, 8000, 1.0), 500);
        assert_eq!(backoff_delay(2, 500, 8000, 1.0), 1000);
        assert_eq!(backoff_delay(10, 500, 8000, 1.0), 8000, "le plafond tient");
        assert_eq!(
            backoff_delay(1, 500, 8000, 0.0),
            0,
            "full jitter peut tomber a zero"
        );
    }

    #[test]
    fn le_jitter_reste_dans_le_plafond_meme_hors_intervalle() {
        // `random` vient de l'appelant : la fonction promet un delai dans
        // [0, plafond], donc elle le borne au lieu de le supposer valide.
        assert_eq!(
            backoff_delay(1, 500, 8000, 1.5),
            500,
            "au-dela de 1, on plafonne au lieu de depasser le plafond"
        );
        assert_eq!(
            backoff_delay(3, 500, 8000, -1.0),
            0,
            "en dessous de 0, on retombe sur zero"
        );
    }

    #[test]
    fn un_erreur_non_reessayable_ne_boucle_pas() {
        let mut calls = 0;
        let result: Result<(), _> = with_retry(
            |_| {
                calls += 1;
                Err(ProviderError::new("401", ErrorKind::Auth))
            },
            &fast(),
        );
        assert!(result.is_err());
        assert_eq!(calls, 1, "un 401 ne se rejoue jamais");
    }

    #[test]
    fn un_reseau_transitoire_est_rejoue_puis_abandonne() {
        let mut calls = 0;
        let result: Result<(), _> = with_retry(
            |_| {
                calls += 1;
                Err(ProviderError::new("connexion refusee", ErrorKind::Network))
            },
            &fast(),
        );
        assert!(result.is_err());
        assert_eq!(calls, 3, "3 tentatives puis on rend l'erreur");
    }

    #[test]
    fn un_flux_commence_n_est_jamais_rejoue() {
        let opts = fast();
        let mut emitted: Vec<String> = Vec::new();
        let mut emit = |event: ProviderEvent| {
            if let ProviderEvent::Text { delta } = event {
                emitted.push(delta);
            }
            ControlFlow::Continue(())
        };
        let mut attempts = 0;
        let result = stream_with_retry(
            |_, sink| {
                attempts += 1;
                // Des tokens partent, PUIS le flux casse : rejouer dupliquerait le texte.
                let _ = sink(ProviderEvent::Text {
                    delta: "deja vu".into(),
                });
                Err(ProviderError::new("coupure", ErrorKind::Network))
            },
            &mut emit,
            &opts,
        );
        assert!(result.is_err());
        assert_eq!(attempts, 1, "un flux commence ne se rejoue pas");
        assert_eq!(emitted, vec!["deja vu".to_string()]);
    }

    #[test]
    fn un_flux_qui_echoue_avant_le_premier_token_est_rejoue() {
        let opts = fast();
        let mut seen: Vec<String> = Vec::new();
        let mut emit = |event: ProviderEvent| {
            if let ProviderEvent::Text { delta } = event {
                seen.push(delta);
            }
            ControlFlow::Continue(())
        };
        let mut attempts = 0;
        let result = stream_with_retry(
            |attempt, sink| {
                attempts += 1;
                if attempt == 1 {
                    return Err(ProviderError::new("503", ErrorKind::Server));
                }
                let _ = sink(ProviderEvent::Text { delta: "ok".into() });
                Ok(())
            },
            &mut emit,
            &opts,
        );
        assert!(result.is_ok(), "le second essai passe");
        assert_eq!(attempts, 2);
        assert_eq!(seen, vec!["ok".to_string()], "aucun doublon");
    }
}
