//! Parsing et reparation des arguments d'outil.
//!
//! Les modeles produisent du JSON *presque* valide : fences Markdown, virgules
//! finales, guillemets simples, arguments parfois vides. Plutot que d'echouer
//! (ou de perdre le tour), on tente une reparation ; en cas d'echec on renvoie
//! l'erreur AU MODELE, qui corrige tres bien lui-meme au tour suivant.

use regex::Regex;
use serde_json::{Map, Value};
use std::sync::LazyLock;

pub type Args = Map<String, Value>;

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedArgs {
    Ok { value: Args, repaired: bool },
    Err { error: String },
}

pub fn parse_tool_args(raw: &str) -> ParsedArgs {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedArgs::Ok {
            value: Args::new(),
            repaired: true,
        };
    }
    if let Some(value) = try_parse(trimmed) {
        return ParsedArgs::Ok {
            value,
            repaired: false,
        };
    }
    let repaired_text = repair(trimmed);
    if repaired_text != trimmed
        && let Some(value) = try_parse(&repaired_text)
    {
        return ParsedArgs::Ok {
            value,
            repaired: true,
        };
    }
    ParsedArgs::Err {
        error: format!(
            "arguments JSON invalides: {}. Renvoyer un objet JSON valide.",
            snippet(trimmed)
        ),
    }
}

fn try_parse(text: &str) -> Option<Args> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

static FENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)^```(?:json)?\s*(.*?)\s*```$").expect("fence"));
static TRAILING_COMMA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r",\s*([}\]])").expect("virgule finale"));

fn repair(text: &str) -> String {
    let mut next = text.to_string();
    if let Some(captures) = FENCE.captures(&next) {
        next = captures[1].to_string();
    }
    next = TRAILING_COMMA.replace_all(&next, "$1").to_string();
    // Guillemets simples autour de cles/valeurs simples, seulement s'il n'y a
    // aucun guillemet double (sinon on casserait du JSON deja correct).
    if !next.contains('"') {
        next = next.replace('\'', "\"");
    }
    next.trim().to_string()
}

fn snippet(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() > 120 {
        format!("{}...", chars[..120].iter().collect::<String>())
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(raw: &str) -> (Args, bool) {
        match parse_tool_args(raw) {
            ParsedArgs::Ok { value, repaired } => (value, repaired),
            ParsedArgs::Err { error } => panic!("attendu valide, eu: {error}"),
        }
    }

    #[test]
    fn un_json_correct_passe_tel_quel() {
        let (value, repaired) = ok(r#"{"path":"a.rs"}"#);
        assert_eq!(value.get("path"), Some(&Value::String("a.rs".into())));
        assert!(!repaired);
    }

    #[test]
    fn les_fences_markdown_et_virgules_finales_sont_reparees() {
        let (value, repaired) = ok("```json\n{\"path\": \"a.rs\",}\n```");
        assert_eq!(value.get("path"), Some(&Value::String("a.rs".into())));
        assert!(repaired, "on signale la reparation");
    }

    #[test]
    fn les_guillemets_simples_sont_acceptes_s_il_n_y_a_pas_de_double() {
        let (value, _) = ok("{'path': 'a.rs'}");
        assert_eq!(value.get("path"), Some(&Value::String("a.rs".into())));
    }

    #[test]
    fn une_chaine_vide_donne_un_objet_vide() {
        let (value, repaired) = ok("   ");
        assert!(value.is_empty());
        assert!(repaired);
    }

    #[test]
    fn un_json_casse_renvoie_une_erreur_pour_le_modele() {
        match parse_tool_args("{\"path\": ") {
            ParsedArgs::Err { error } => assert!(error.contains("JSON invalides"), "{error}"),
            ParsedArgs::Ok { .. } => panic!("un JSON tronque ne doit pas passer"),
        }
        assert!(
            matches!(parse_tool_args("[1,2]"), ParsedArgs::Err { .. }),
            "un tableau n'est pas un objet"
        );
    }
}
