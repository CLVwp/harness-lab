//! Validation legere des arguments contre le schema JSON de l'outil.
//!
//! On ne valide que ce qui evite un tour perdu : les cles requises presentes et
//! le type de base. Un JSON Schema complet demanderait une dependance pour un
//! gain nul — c'est le modele qui corrige, pas le validateur.

use serde_json::Value;

/// Verifie `required` et les types declares. Renvoie les erreurs (vide = valide).
pub fn validate_args(schema: &Value, args: &serde_json::Map<String, Value>) -> Vec<String> {
    let mut errors = Vec::new();
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required.iter().filter_map(Value::as_str) {
            if !args.contains_key(key) {
                errors.push(format!("{key} est requis"));
            }
        }
    }
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        for (key, expected) in properties {
            let Some(actual) = args.get(key) else {
                continue;
            };
            let wanted = expected.get("type").and_then(Value::as_str).unwrap_or("");
            let ok = match wanted {
                "string" => actual.is_string(),
                "integer" => actual.is_i64() || actual.is_u64(),
                "number" => actual.is_number(),
                "boolean" => actual.is_boolean(),
                "array" => actual.is_array(),
                "object" => actual.is_object(),
                _ => true,
            };
            if !ok {
                errors.push(format!("{key} doit etre de type {wanted}"));
            }
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(value: Value) -> serde_json::Map<String, Value> {
        // On consomme la valeur : `as_object().cloned()` recopiait tout l'objet
        // pour une fonction de test qui n'en fait qu'un usage.
        match value {
            Value::Object(map) => map,
            other => panic!("objet attendu, eu {other}"),
        }
    }

    #[test]
    fn les_cles_requises_et_les_types_sont_verifies() {
        let schema = json!({
            "type": "object",
            "properties": { "path": { "type": "string" }, "limit": { "type": "integer" } },
            "required": ["path"]
        });
        assert!(validate_args(&schema, &args(json!({"path": "a"}))).is_empty());
        assert_eq!(
            validate_args(&schema, &args(json!({}))),
            vec!["path est requis".to_string()]
        );
        assert_eq!(
            validate_args(&schema, &args(json!({"path": 3}))),
            vec!["path doit etre de type string".to_string()]
        );
        assert!(
            validate_args(&schema, &args(json!({"path": "a", "limit": "x"})))
                .contains(&"limit doit etre de type integer".to_string())
        );
    }

    #[test]
    fn une_cle_inconnue_est_toleree() {
        let schema = json!({ "type": "object", "properties": {}, "required": [] });
        assert!(validate_args(&schema, &args(json!({"extra": 1}))).is_empty());
    }
}
