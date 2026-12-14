//! Estimation de tokens.
//!
//! On n'a pas de tokenizer par provider (et on ne veut pas d'une dependance de
//! 40 Mo pour ca). On approxime, puis on CORRIGE avec les compteurs reels
//! renvoyes par l'API (`usage`). Le facteur `chars/token` est mesure, pas devine.
//!
//! A retenir : pour du code, ~3.5 caracteres par token ; pour du francais, ~4.
//! Se tromper de 15 % est acceptable : on garde une marge (reserve output).

use harness_core::types::{Message, Usage};

/// Ratio mesure, garde sous forme de **fraction entiere** : 10 caracteres pour
/// 3.6 tokens. Un flottant ici ferait dependre l'arrondi de la plateforme, alors
/// que `div_ceil` sur des entiers donne le majorant exact, sans `as` douteux.
const TOKENS_NUM: u64 = 10;
const TOKENS_DEN: u64 = 36;
/// Cout fixe par message (balises de role, separateurs ajoutes par l'API).
pub const MESSAGE_OVERHEAD: u64 = 4;

pub fn estimate_tokens(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let chars = text.chars().count() as u64;
    // `saturating_mul` : on ne veut pas d'un debordement sur une entree
    // pathologique, meme si la memoire l'interdit en pratique.
    chars.saturating_mul(TOKENS_NUM).div_ceil(TOKENS_DEN).max(1)
}

pub fn estimate_message_tokens(message: &Message) -> u64 {
    let calls: u64 = message
        .tool_calls()
        .iter()
        .map(|call| {
            estimate_tokens(&call.name) + estimate_tokens(&call.args_json) + MESSAGE_OVERHEAD
        })
        .sum();
    estimate_tokens(message.content()) + calls + MESSAGE_OVERHEAD
}

pub fn estimate_conversation_tokens(messages: &[Message]) -> u64 {
    messages.iter().map(estimate_message_tokens).sum()
}

pub fn add_usage(a: Usage, b: Usage) -> Usage {
    Usage {
        input_tokens: a.input_tokens + b.input_tokens,
        output_tokens: a.output_tokens + b.output_tokens,
    }
}

/// Calibration : compare l'estimation au compteur reel du provider.
/// Un ratio > 1.3 ou < 0.7 signale un estimateur a ajuster.
// Le rapport est un `f64` par construction (c'est un ratio a comparer a 0.7 et
// 1.3) : les deux conversions sont donc voulues, et `as f64` est le seul moyen
// d'y arriver sans dependance.
#[allow(clippy::cast_precision_loss)]
pub fn calibrate(messages: &[Message], real_input_tokens: u64) -> f64 {
    if real_input_tokens == 0 {
        return 1.0;
    }
    estimate_conversation_tokens(messages) as f64 / real_input_tokens as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_core::types::ToolCall;

    #[test]
    fn l_estimation_est_majorante_et_jamais_nulle_sur_du_texte() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("a"), 1);
        // 36 caracteres = 10 tokens a 3.6
        assert_eq!(estimate_tokens(&"a".repeat(36)), 10);
        assert_eq!(
            estimate_tokens(&"é".repeat(36)),
            10,
            "on compte les caracteres, pas les octets"
        );
    }

    #[test]
    fn un_appel_d_outil_coute_plus_qu_un_message_simple() {
        let simple = Message::user("salut");
        let with_call = Message::assistant_with(
            None,
            "je lis",
            vec![ToolCall {
                id: "c1".into(),
                name: "read_file".into(),
                args_json: "{\"path\":\"a.rs\"}".into(),
            }],
        );
        assert!(estimate_message_tokens(&with_call) > estimate_message_tokens(&simple));
    }

    #[test]
    fn la_calibration_compare_estimation_et_reel() {
        let messages = vec![Message::user("a".repeat(360))];
        let estimated = estimate_conversation_tokens(&messages);
        assert!((calibrate(&messages, estimated) - 1.0).abs() < 1e-9);
        assert!(
            calibrate(&messages, estimated * 2) < 0.7,
            "le provider compte deux fois moins : estimateur a revoir"
        );
    }
}
