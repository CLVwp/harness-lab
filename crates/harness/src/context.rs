//! Gestion du contexte : le vrai sujet d'un harness.
//!
//! Un agent de code meurt de deux facons : il boucle, ou il sature sa fenetre.
//! Ici on traite la saturation en trois passes, du moins destructeur au plus :
//!
//!  1. Tronquer les vieux resultats d'outils (un `grep` de 4000 tokens ne sert
//!     generalement plus apres deux tours, alors que la question reste importante).
//!  2. Supprimer les segments les plus anciens, par blocs indivisibles.
//!  3. Dernier recours : couper en deux le contenu le plus long.
//!
//! Pourquoi des SEGMENTS et pas des messages ? Parce qu'un message `tool` est
//! orphelin sans l'assistant qui l'a demande : la plupart des APIs rejettent la
//! conversation. On ne coupe jamais au milieu d'un echange d'outils.

use crate::tokens::{estimate_conversation_tokens, estimate_message_tokens};
use harness_core::types::{Message, Role};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy)]
pub struct ContextOptions {
    /// Tokens d'entree disponibles (fenetre moins la sortie reservee).
    pub budget: u64,
    /// Nombre de segments recents a ne jamais supprimer.
    pub keep_recent_segments: usize,
    /// Cap par resultat d'outil, en tokens.
    pub tool_result_cap_tokens: u64,
}

impl Default for ContextOptions {
    fn default() -> Self {
        Self {
            budget: 30_000,
            keep_recent_segments: 2,
            tool_result_cap_tokens: 1500,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContextPlan {
    pub messages: Vec<Message>,
    pub before_tokens: u64,
    pub after_tokens: u64,
    pub dropped_segments: usize,
    pub truncated_tool_results: usize,
    /// Dernier recours : messages (hors systeme) coupes en deux pour tenir.
    pub hard_truncated_messages: usize,
    pub over_budget: bool,
    /// true si la passe 1, 2 ou 3 a modifie la conversation.
    pub changed: bool,
}

fn truncation_note(omitted: usize) -> String {
    format!("\n[... resultat tronque par le harness : {omitted} caracteres omis ...]")
}

pub fn split_segments(messages: &[Message]) -> (Vec<Message>, Vec<Vec<Message>>) {
    let system: Vec<Message> = messages
        .iter()
        .filter(|m| m.role() == Role::System)
        .cloned()
        .collect();
    let mut segments: Vec<Vec<Message>> = Vec::new();
    for message in messages.iter().filter(|m| m.role() != Role::System) {
        // Un message `user` ouvre un segment : c'est la frontiere d'un tour.
        if segments.is_empty() || message.role() == Role::User {
            segments.push(vec![message.clone()]);
        } else if let Some(last) = segments.last_mut() {
            last.push(message.clone());
        }
    }
    (system, segments)
}

pub fn fit_context(messages: &[Message], opts: ContextOptions) -> ContextPlan {
    let keep_recent = opts.keep_recent_segments.max(1);
    // Ratio inverse de `tokens::estimate_tokens` (10 caracteres pour 3.6 tokens).
    // `saturating_mul` : un cap absurde deborderait en release et s'enroulerait
    // vers une valeur minuscule, donc TOUT serait tronque. `try_from` ne tronque
    // pas non plus sur une cible 32 bits.
    let cap_chars =
        usize::try_from(opts.tool_result_cap_tokens.saturating_mul(36) / 10).unwrap_or(usize::MAX);
    let before_tokens = estimate_conversation_tokens(messages);

    let (system, mut segments) = split_segments(messages);
    let mut dropped = vec![false; segments.len()];
    let mut truncated_tool_results = 0usize;
    // Un message deja tronque garde un contenu > cap (la note explicative) :
    // sans ce garde-fou, la passe 1 le retronquerait indefiniment.
    let mut already_truncated: HashSet<(usize, usize)> = HashSet::new();

    let tokens_now = |segments: &[Vec<Message>], dropped: &[bool]| -> u64 {
        let system_tokens: u64 = system.iter().map(estimate_message_tokens).sum();
        let rest: u64 = segments
            .iter()
            .enumerate()
            .filter(|(index, _)| !dropped[*index])
            .flat_map(|(_, seg)| seg.iter())
            .map(estimate_message_tokens)
            .sum();
        system_tokens + rest
    };

    let mut total = tokens_now(&segments, &dropped);

    // --- Passe 1 : tronquer les resultats d'outils trop gros, du plus gros au plus petit.
    while total > opts.budget {
        let mut best: Option<(usize, usize, usize)> = None; // (seg, msg, longueur)
        for (seg_index, segment) in segments.iter().enumerate() {
            if dropped[seg_index] {
                continue;
            }
            for (msg_index, message) in segment.iter().enumerate() {
                if message.role() != Role::Tool
                    || already_truncated.contains(&(seg_index, msg_index))
                {
                    continue;
                }
                let len = message.content().chars().count();
                if len > cap_chars && best.is_none_or(|(_, _, current)| len > current) {
                    best = Some((seg_index, msg_index, len));
                }
            }
        }
        let Some((seg_index, msg_index, len)) = best else {
            break;
        };

        let omitted = len - cap_chars;
        already_truncated.insert((seg_index, msg_index));
        let kept: String = segments[seg_index][msg_index]
            .content()
            .chars()
            .take(cap_chars)
            .collect();
        segments[seg_index][msg_index] = replace_content(
            &segments[seg_index][msg_index],
            format!("{kept}{}", truncation_note(omitted)),
        );
        truncated_tool_results += 1;
        total = tokens_now(&segments, &dropped);
    }

    // --- Passe 2 : supprimer les segments les plus anciens (jamais les `keep_recent` derniers).
    let mut dropped_segments = 0usize;
    while total > opts.budget {
        let alive: Vec<usize> = dropped
            .iter()
            .enumerate()
            .filter(|(_, dropped)| !**dropped)
            .map(|(i, _)| i)
            .collect();
        if alive.len() <= keep_recent {
            break;
        }
        dropped[alive[0]] = true;
        dropped_segments += 1;
        total = tokens_now(&segments, &dropped);
    }

    // --- Passe 3 : dernier recours. Si meme les derniers segments depassent (un
    // seul gros collage), on coupe le contenu le plus long en deux. Aucun
    // message n'est supprime : la conversation reste structurellement valide.
    let mut hard_truncated_messages = 0usize;
    while total > opts.budget && hard_truncated_messages < 60 {
        let mut longest: Option<(usize, usize, usize)> = None;
        for (seg_index, segment) in segments.iter().enumerate() {
            if dropped[seg_index] {
                continue;
            }
            for (msg_index, message) in segment.iter().enumerate() {
                if message.role() == Role::System {
                    continue;
                }
                let len = message.content().chars().count();
                if longest.is_none_or(|(_, _, current)| len > current) {
                    longest = Some((seg_index, msg_index, len));
                }
            }
        }
        let Some((seg_index, msg_index, len)) = longest else {
            break;
        };
        if len <= 400 {
            break;
        }
        let keep = (len / 2).max(200);
        let omitted = len - keep;
        let kept: String = segments[seg_index][msg_index]
            .content()
            .chars()
            .take(keep)
            .collect();
        segments[seg_index][msg_index] = replace_content(
            &segments[seg_index][msg_index],
            format!("{kept}{}", truncation_note(omitted)),
        );
        hard_truncated_messages += 1;
        total = tokens_now(&segments, &dropped);
    }

    let mut kept: Vec<Message> = system.clone();
    for (index, segment) in segments.into_iter().enumerate() {
        if !dropped[index] {
            kept.extend(segment);
        }
    }
    let after_tokens = total;

    ContextPlan {
        messages: kept,
        before_tokens,
        after_tokens,
        dropped_segments,
        truncated_tool_results,
        hard_truncated_messages,
        over_budget: after_tokens > opts.budget,
        changed: dropped_segments > 0 || truncated_tool_results > 0 || hard_truncated_messages > 0,
    }
}

/// Remplace le contenu en gardant le reste du message (role, id d'appel, etc.).
fn replace_content(message: &Message, content: String) -> Message {
    match message.clone() {
        Message::System { .. } => Message::System { content },
        Message::User { .. } => Message::User { content },
        Message::Assistant {
            reasoning,
            tool_calls,
            ..
        } => Message::Assistant {
            content,
            reasoning,
            tool_calls,
        },
        Message::Tool {
            tool_call_id,
            name,
            is_error,
            ..
        } => Message::Tool {
            tool_call_id,
            name,
            content,
            is_error,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_core::types::ToolCall;

    fn big_tool_result(tokens: u64) -> Message {
        Message::tool(
            "call_1",
            "grep",
            "x".repeat((tokens * 36 / 10) as usize),
            false,
        )
    }

    #[test]
    fn un_plafond_de_sortie_d_outil_absurde_ne_deborde_pas() {
        // Sans `saturating_mul`, `tool_result_cap_tokens * 36` s'enroule en
        // release : le cap devient minuscule et TOUS les resultats sont tronques.
        let messages = vec![
            Message::system("sys"),
            Message::user("question"),
            Message::tool("call_1", "grep", "une sortie courte", false),
        ];
        let plan = fit_context(
            &messages,
            ContextOptions {
                budget: 1_000_000,
                keep_recent_segments: 2,
                tool_result_cap_tokens: u64::MAX,
            },
        );
        assert_eq!(
            plan.truncated_tool_results, 0,
            "un cap enorme ne doit rien tronquer"
        );
        assert!(!plan.changed);
    }

    #[test]
    fn les_segments_ne_coupent_jamais_un_echange_d_outils() {
        let messages = vec![
            Message::system("sys"),
            Message::user("question"),
            Message::assistant_with(
                None,
                "je regarde",
                vec![ToolCall {
                    id: "c1".into(),
                    name: "grep".into(),
                    args_json: "{}".into(),
                }],
            ),
            Message::tool("c1", "grep", "resultat", false),
            Message::user("encore"),
        ];
        let (system, segments) = split_segments(&messages);
        assert_eq!(system.len(), 1);
        assert_eq!(segments.len(), 2, "un user ouvre un segment");
        assert_eq!(
            segments[0].len(),
            3,
            "assistant + tool restent colles a leur user"
        );
    }

    #[test]
    fn un_gros_resultat_d_outil_est_tronque_et_marque() {
        let messages = vec![
            Message::system("sys"),
            Message::user("q"),
            big_tool_result(4000),
        ];
        let plan = fit_context(
            &messages,
            ContextOptions {
                budget: 2000,
                ..Default::default()
            },
        );
        assert_eq!(plan.truncated_tool_results, 1);
        assert!(plan.changed);
        // Le marquage est ce qui evite la boucle infinie de troncature.
        assert!(
            plan.messages
                .last()
                .expect("message")
                .content()
                .contains("tronque par le harness")
        );
        assert!(plan.after_tokens <= 2000, "{} > 2000", plan.after_tokens);
    }

    #[test]
    fn une_seconde_passe_ne_retronque_pas_le_meme_message() {
        let messages = vec![
            Message::system("sys"),
            Message::user("q"),
            big_tool_result(4000),
        ];
        let plan = fit_context(
            &messages,
            ContextOptions {
                budget: 10,
                ..Default::default()
            },
        );
        assert_eq!(
            plan.truncated_tool_results, 1,
            "un message deja marque n'est pas retronque"
        );
    }

    #[test]
    fn les_segments_recents_sont_conserves_meme_hors_budget() {
        let mut messages = vec![Message::system("sys")];
        for turn in 0..4 {
            messages.push(Message::user(format!("tour {turn} {}", "a".repeat(2000))));
            messages.push(Message::tool("c", "bash", "b".repeat(2000), false));
        }
        let plan = fit_context(
            &messages,
            ContextOptions {
                budget: 3000,
                ..Default::default()
            },
        );
        assert!(plan.dropped_segments > 0, "des vieux segments partent");
        let users = plan
            .messages
            .iter()
            .filter(|m| m.role() == Role::User)
            .count();
        assert!(users <= 2, "les segments recents gardent la main : {users}");
        assert!(
            plan.messages.iter().any(|m| m.role() == Role::Tool),
            "jamais un tool orphelin"
        );
    }

    #[test]
    fn un_seul_tour_enorme_est_coupe_en_deux_sans_perdre_le_message() {
        let messages = vec![Message::system("sys"), Message::user("z".repeat(40_000))];
        let plan = fit_context(
            &messages,
            ContextOptions {
                budget: 1000,
                ..Default::default()
            },
        );
        assert!(
            plan.hard_truncated_messages >= 1,
            "le dernier recours coupe le contenu"
        );
        assert_eq!(plan.messages.len(), 2, "aucun message supprime");
        assert!(
            plan.messages[1]
                .content()
                .contains("tronque par le harness")
        );
    }
}
