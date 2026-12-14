//! Compaction : quand tronquer ne suffit plus.
//!
//! Tronquer garde les recents et jette les anciens : on perd le fil de la tache.
//! Compacter remplace les vieux segments par un RESUME produit par le modele.
//! C'est un appel de plus (donc du temps et des tokens) : on ne le declenche que
//! lorsque la troncature simple ne suffit pas.
//!
//! Le piege classique : compacter le prompt systeme. On ne resume donc que les
//! segments conversationnels, jamais les instructions.

use crate::context::split_segments;
use harness_core::accumulate::Accumulator;
use harness_core::errors::ProviderError;
use harness_core::types::{ChatRequest, Message, Provider, Usage};
use std::ops::ControlFlow;

const COMPACTION_INSTRUCTION: &str = "Resume la conversation ci-dessus pour qu'un agent de code \
puisse CONTINUER le travail sans l'historique complet.

Format attendu, court et factuel:
## Objectif
(la demande de l'utilisateur, en une phrase)
## Fait
(ce qui a ete modifie ou verifie, avec chemins de fichiers)
## Etat actuel
(ce qui marche, ce qui casse, la derniere erreur connue)
## Prochaines etapes
(ce qui reste a faire)

Ne romance pas. Pas de conclusion. Si une info est incertaine, ecris \"incertain\".";

pub struct CompactionResult {
    pub messages: Vec<Message>,
    pub summary: String,
    pub summarized_segments: usize,
    pub usage: Usage,
}

/// Remplace les vieux segments par un resume. Renvoie `None` quand il n'y a pas
/// assez de segments pour que ca vaille la peine (il faut garder 2 tours bruts).
pub fn compact_history(
    provider: &dyn Provider,
    model: &str,
    messages: &[Message],
    keep_recent_segments: usize,
    temperature: Option<f32>,
) -> Result<Option<CompactionResult>, ProviderError> {
    let keep_recent = keep_recent_segments.max(1);
    let (system, segments) = split_segments(messages);
    if segments.len() <= keep_recent {
        return Ok(None);
    }

    let cut = segments.len() - keep_recent;
    let mut request: Vec<Message> = system.clone();
    request.extend(segments[..cut].iter().flatten().cloned());
    request.push(Message::user(COMPACTION_INSTRUCTION));

    // Sans outils : on veut un resume, pas un tour d'agent.
    let mut chat = ChatRequest::new(model, request);
    chat.temperature = Some(temperature.unwrap_or(0.1));
    chat.max_output_tokens = Some(800);

    let mut accumulator = Accumulator::new();
    provider.chat(&chat, &mut |event| {
        accumulator.push(event);
        ControlFlow::Continue(())
    })?;
    let turn = accumulator.result();
    let summary = match turn.content.trim() {
        "" => "(resume vide)".to_string(),
        text => text.to_string(),
    };

    let mut out = system;
    out.push(Message::user(format!(
        "[RESUME DE LA CONVERSATION PRECEDENTE \u{2014} produit par compaction, a traiter comme du contexte]\n{summary}"
    )));
    out.extend(segments[cut..].iter().flatten().cloned());

    Ok(Some(CompactionResult {
        messages: out,
        summary,
        summarized_segments: cut,
        usage: turn.usage,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_core::providers::mock::{MockProvider, MockTurn};

    fn conversation(turns: usize) -> Vec<Message> {
        let mut messages = vec![Message::system("SYSTEME")];
        for i in 0..turns {
            messages.push(Message::user(format!("demande {i}")));
            messages.push(Message::assistant(format!("reponse {i}")));
        }
        messages
    }

    #[test]
    fn les_vieux_tours_deviennent_un_resume_et_les_recents_restent_bruts() {
        let provider = MockProvider::new(vec![MockTurn::text("## Objectif\nfaire X")]);
        let result = compact_history(&provider, "mock-1", &conversation(4), 2, None)
            .expect("compaction")
            .expect("assez de segments");

        assert_eq!(result.summarized_segments, 2, "4 tours moins les 2 gardes");
        assert_eq!(
            result.messages[0],
            Message::system("SYSTEME"),
            "le prompt systeme n'est jamais resume"
        );
        let resume = result.messages[1].content();
        assert!(
            resume.starts_with("[RESUME DE LA CONVERSATION PRECEDENTE"),
            "{resume}"
        );
        assert!(resume.contains("## Objectif"));
        // Les deux derniers tours sont intacts : c'est ce qui permet de continuer.
        assert_eq!(result.messages[2].content(), "demande 2");
        assert_eq!(result.messages[5].content(), "reponse 3");
        assert_eq!(result.messages.len(), 6);
    }

    #[test]
    fn deux_tours_ne_suffisent_pas_a_compacter() {
        let provider = MockProvider::new(vec![MockTurn::text("inutile")]);
        let result =
            compact_history(&provider, "mock-1", &conversation(2), 2, None).expect("compaction");
        assert!(result.is_none(), "on garde les 2 derniers tours bruts");
        assert!(
            provider.calls().is_empty(),
            "aucun appel au modele pour rien"
        );
    }

    #[test]
    fn un_resume_vide_ne_casse_pas_la_conversation() {
        let provider = MockProvider::new(vec![MockTurn::text("   ")]);
        let result = compact_history(&provider, "mock-1", &conversation(3), 2, None)
            .expect("compaction")
            .expect("assez de segments");
        assert!(result.summary.contains("(resume vide)"));
    }
}
