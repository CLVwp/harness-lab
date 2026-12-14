//! Les commandes `/`. Elles pilotent l'agent, elles ne parlent pas au modele.
//!
//! Une commande rend du TEXTE (l'UI l'affiche tel quel) : pas de couleur, pas de
//! markup. Le rendu reste dans `ui`, la decision reste ici.

use crate::config::AppConfig;
use harness::agent::Agent;
use harness::compaction::compact_history;
use harness::permissions::{Decision, PermissionMode, Policy};
use harness::platform::{OsKind, detect};
use harness::session::{BashLog, SessionStore};
use harness::tokens::estimate_conversation_tokens;
use harness::tools::ToolRegistry;
use harness_core::Provider;
// `write!`/`writeln!` sur une `String` : import anonyme pour ne pas entrer en
// collision avec `io::Write`.
use std::fmt::Write as _;
use std::time::Duration;

/// Ce que la commande demande a l'UI de faire.
pub enum Outcome {
    /// Afficher ce texte dans le transcript.
    Render(String),
    Clear,
    /// Quitter proprement.
    Exit,
}

pub fn dispatch(
    line: &str,
    agent: &mut Agent,
    cfg: &AppConfig,
    registry: &ToolRegistry,
    provider: &dyn Provider,
) -> Option<Outcome> {
    let mut parts = line.trim().splitn(2, char::is_whitespace);
    let name = parts.next().unwrap_or_default();
    let arg = parts.next().unwrap_or("").trim();
    let render = |text: String| Some(Outcome::Render(text));

    match name {
        "/help" => render(help()),
        "/exit" | "/quit" => Some(Outcome::Exit),
        "/mode" => render(mode(agent, arg)),
        "/tools" => render(tools(agent, registry)),
        "/context" => render(context(agent, cfg)),
        "/compact" => render(compact(agent, cfg, provider)),
        "/clear" => {
            if let Some(store) = agent.session()
                && let Err(error) = store.rewrite(Vec::new())
            {
                return render(format!("effacement impossible : {error}"));
            }
            agent.set_history(Vec::new());
            Some(Outcome::Clear)
        }
        "/sessions" => render(sessions(cfg)),
        "/resume" => render(resume(agent, cfg, arg)),
        "/bash" => render(bash(agent)),
        "/io" => render(
            "garde-fou I/O : absent de la version Rust (le compteur d'ecritures TS n'a pas ete porte).".into(),
        ),
        "/ssd" => render(ssd(cfg)),
        _ => None,
    }
}

/// La table des commandes. Une seule, pour deux lecteurs : `/help` la liste, la
/// palette `/` la complete. Deux tables divergeraient au premier ajout — et
/// c'est exactement comme ca qu'une commande devient invisible.
pub const COMMANDS: [(&str, &str); 12] = [
    ("/help", "liste les commandes disponibles"),
    (
        "/mode [m]",
        "permissions : read-only | default | accept | auto",
    ),
    ("/tools", "outils et permissions effectives"),
    ("/context", "etat du contexte, du budget, de la session"),
    ("/compact", "resume les vieux tours via le modele"),
    ("/clear", "vide la conversation (garde le prompt systeme)"),
    ("/sessions", "liste les sessions sur disque"),
    ("/resume <id>", "reprend une session a chaud"),
    (
        "/bash",
        "commandes bash de la session (code, duree, taille)",
    ),
    ("/io", "compteur disque indisponible en Rust"),
    ("/ssd", "sante du disque (SMART)"),
    ("/exit", "quitter"),
];

fn help() -> String {
    let mut out = String::from("Commandes:\n");
    for (name, description) in COMMANDS {
        let _ = writeln!(out, "  {name:<12} {description}");
    }
    out.push_str("\nRaccourcis: Entree = envoyer, Ctrl+C = interrompre, Ctrl+Q = quitter, molette/PageUp = defiler.\n");
    out.push_str("Souris: glisser sur le transcript selectionne AU CARACTERE et copie (OSC52).");
    out
}

fn mode(agent: &Agent, arg: &str) -> String {
    let policy = agent.policy();
    let Ok(mut guard) = policy.lock() else {
        return "politique de permissions illisible".into();
    };
    if arg.is_empty() {
        let mut out = format!("mode actuel: {}\n", guard.mode.as_str());
        for candidate in PermissionMode::all() {
            let mark = if candidate == guard.mode { '*' } else { ' ' };
            let _ = writeln!(
                out,
                "  {mark}{:<10} {}",
                candidate.as_str(),
                candidate.info()
            );
        }
        return out.trim_end().to_string();
    }
    match PermissionMode::parse(arg) {
        Some(parsed) => {
            *guard = Policy::new(parsed);
            format!("mode: {} \u{2014} {}", parsed.as_str(), parsed.info())
        }
        None => format!("mode inconnu: {arg} (essayez: read-only, default, accept, auto)"),
    }
}

fn tools(agent: &Agent, registry: &ToolRegistry) -> String {
    let policy = match agent.policy().lock() {
        Ok(policy) => policy.clone(),
        Err(_) => return "politique illisible".into(),
    };
    let mut out = String::new();
    for tool in registry.tools() {
        let decision = policy
            .tools
            .get(tool.name())
            .copied()
            .unwrap_or(policy.default);
        let kind = if tool.read_only() {
            "lecture"
        } else {
            "ecriture"
        };
        let description: String = tool.description().chars().take(60).collect();
        let _ = writeln!(
            out,
            "  {:<12} {:<9} {:<6} {description}",
            tool.name(),
            kind,
            decision_str(decision)
        );
    }
    out.trim_end().to_string()
}

fn decision_str(decision: Decision) -> &'static str {
    match decision {
        Decision::Allow => "allow",
        Decision::Deny => "deny",
        Decision::Ask => "ask",
    }
}

fn context(agent: &Agent, cfg: &AppConfig) -> String {
    let tokens = estimate_conversation_tokens(agent.messages());
    let mode = agent
        .policy()
        .lock()
        .map_or(PermissionMode::Default, |p| p.mode);
    let session = agent.session().map_or_else(
        || "(non persistee)".to_string(),
        |store| format!("{} ({})", store.meta.id, store.file.display()),
    );
    let platform = detect(&cfg.cwd);
    format!(
        "messages      : {}\ncontexte      : ~{tokens} tokens (budget {})\nprovider      : {}\nshell         : {}\npermissions   : {} \u{2014} {}\nsession       : {session}\ncwd           : {}",
        agent.messages().len(),
        cfg.context_budget,
        cfg.label(),
        platform.summary(),
        mode.as_str(),
        mode.info(),
        cfg.cwd.display()
    )
}

fn compact(agent: &mut Agent, cfg: &AppConfig, provider: &dyn Provider) -> String {
    let before = estimate_conversation_tokens(agent.messages());
    let result = compact_history(provider, &cfg.model(), agent.messages(), 2, cfg.temperature);
    match result {
        Ok(Some(result)) => {
            let after = estimate_conversation_tokens(&result.messages);
            if let Some(store) = agent.session() {
                store.record_usage(result.usage);
                if let Err(error) = store.rewrite(result.messages.clone()) {
                    return format!("compaction non sauvegardee : {error}");
                }
            }
            agent.set_history(result.messages);
            format!(
                "compaction: {before} -> {after} tokens ({} segment(s) resumes)",
                result.summarized_segments
            )
        }
        Ok(None) => {
            "rien a compacter : il faut au moins 3 tours (les 2 derniers restent bruts).".into()
        }
        Err(error) => format!(
            "compaction impossible ({}): {}",
            error.kind.as_str(),
            error.message
        ),
    }
}

fn sessions(cfg: &AppConfig) -> String {
    let infos = SessionStore::inspect(&cfg.session_dir);
    if infos.is_empty() {
        return format!("aucune session dans {}", cfg.session_dir.display());
    }
    let mut out = format!(
        "sessions dans {} ({})\n",
        cfg.session_dir.display(),
        infos.len()
    );
    for info in infos {
        let created = info
            .meta
            .created_at
            .get(..16)
            .unwrap_or(&info.meta.created_at)
            .replace('T', " ");
        let _ = writeln!(
            out,
            "  {}  {created}  {}/{}  {} msg  {} o\n    {}",
            info.meta.id,
            info.meta.provider,
            info.meta.model,
            info.messages,
            info.bytes,
            info.first_user.unwrap_or_default()
        );
    }
    out.push_str("\nreprendre : /resume <id>");
    out
}

fn resume(agent: &mut Agent, cfg: &AppConfig, arg: &str) -> String {
    if !cfg.persist {
        return "reprise desactivee par --no-session".into();
    }
    if arg.is_empty() {
        return "usage: /resume <id ou prefixe> \u{2014} /sessions liste les ids".into();
    }
    let sessions = SessionStore::list(&cfg.session_dir);
    let meta = if let Some(exact) = sessions.iter().find(|m| m.id == arg) {
        exact
    } else {
        let mut candidates = sessions.iter().filter(|m| m.id.starts_with(arg));
        let Some(first) = candidates.next() else {
            return format!("aucune session ne commence par {arg}");
        };
        if candidates.next().is_some() {
            return format!("prefixe ambigu : {arg} (voir /sessions)");
        }
        first
    };
    match SessionStore::open(&cfg.session_dir, &meta.id) {
        Ok(store) => {
            let history = store.messages();
            let count = history.len();
            agent.set_history(history);
            // `store` n'est plus utilise apres : on le deplace au lieu de
            // cloner un `Arc` qui n'a qu'un proprietaire.
            let store = std::sync::Arc::new(store);
            agent.set_session(Some(store));
            format!("session reprise : {} ({count} messages)", meta.id)
        }
        Err(error) => format!("session {} illisible: {error}", meta.id),
    }
}

// Les `as f64` de ce bloc ne servent qu'a produire un affichage lisible
// (« 12.3 Mo », « 2.4 s ») : la perte de precision est le but, pas un accident.
#[allow(clippy::cast_precision_loss)]
fn bash(agent: &Agent) -> String {
    let Some(store) = agent.session() else {
        return "aucune session : pas d'historique bash".into();
    };
    let log = store.bash_log();
    if log.is_empty() {
        return "aucune commande bash dans cette session".into();
    }
    let bytes = |value: usize| -> String {
        if value >= 1_048_576 {
            format!("{:.1} Mo", value as f64 / 1_048_576.0)
        } else if value >= 1024 {
            format!("{:.1} Ko", value as f64 / 1024.0)
        } else {
            format!("{value} o")
        }
    };
    let total_out: usize = log.iter().map(|entry| entry.out_bytes).sum();
    let total_ms: u64 = log.iter().map(|entry| entry.ms).sum();
    let mut out = format!(
        "bash: {} commande(s), sortie cumulee {}, duree cumulee {:.1} s\n",
        log.len(),
        bytes(total_out),
        total_ms as f64 / 1000.0
    );
    let mut longest: Vec<_> = log.iter().collect();
    longest.sort_by_key(|entry| std::cmp::Reverse(entry.ms));
    out.push_str("\nplus longues:\n");
    for entry in longest.iter().take(5) {
        out.push_str(&format_bash(entry, &bytes));
    }
    out.push_str("\nrecentes:\n");
    // Les 10 dernieres, dans l'ordre chronologique : une tranche sur la fin
    // suffit, la ou `rev().take(10).collect().into_iter().rev()` allouait une
    // `Vec` de references pour rien.
    for entry in &log[log.len().saturating_sub(10)..] {
        out.push_str(&format_bash(entry, &bytes));
    }
    out
}

// Meme raison que `bash` : formatage lisible d'une duree.
#[allow(clippy::cast_precision_loss)]
fn format_bash(entry: &BashLog, bytes: &dyn Fn(usize) -> String) -> String {
    let status = if entry.timed_out {
        "TIMEOUT".to_string()
    } else {
        match entry.code {
            Some(0) => "ok".to_string(),
            Some(code) => format!("ko({code})"),
            None => "-".to_string(),
        }
    };
    let cmd: String = entry.cmd.chars().take(90).collect();
    format!(
        "  [{status:<7}] {:>6.1}s {:>9}  {cmd}\n",
        entry.ms as f64 / 1000.0,
        bytes(entry.out_bytes)
    )
}

fn ssd(cfg: &AppConfig) -> String {
    let platform = detect(&cfg.cwd);
    let command = match platform.os_kind {
        OsKind::Windows => {
            "powershell -NoProfile -Command \"$dp = Get-PhysicalDisk; $dp | Select-Object FriendlyName,MediaType,HealthStatus | Format-Table -AutoSize; Get-CimInstance -Namespace root/wmi -ClassName MSFT_StorageReliabilityCounter -ErrorAction SilentlyContinue | Select-Object InstanceName,Wear,Temperature,ReadErrorsTotal,WriteErrorsTotal | Format-Table -AutoSize\"".to_string()
        }
        OsKind::Mac => "diskutil info / | grep -Ei \"solid state|smart status|media error\" ; if command -v smartctl >/dev/null 2>&1; then smartctl -A disk0 2>/dev/null | grep -Ei \"wear|percent|written|error|health\"; else echo \"smartctl absent (brew install smartmontools)\"; fi".to_string(),
        _ => "dev=$(df -P . | awk 'NR==2{print $1}'); case \"$dev\" in /dev/nvme*) nvme smart-log \"$dev\" 2>/dev/null | grep -Ei \"wear|percent|used|written|error|critical\";; /dev/*) smartctl -A \"$dev\" 2>/dev/null | grep -Ei \"wear|percent|used|written|error\" || echo \"smartctl absent (apt-get install smartmontools)\";; *) echo \"device racine: $dev\";; esac".to_string(),
    };
    let result = harness::tools::bash::run_shell(&command, &cfg.cwd, Duration::from_secs(15), None);
    let all = format!("{}\n{}", result.stdout, result.stderr);
    let interesting: Vec<&str> = all
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            [
                "wear",
                "percent",
                "used",
                "written",
                "error",
                "health",
                "smart",
                "solid state",
                "critical",
                "temperature",
                "media",
            ]
            .iter()
            .any(|needle| lower.contains(needle))
        })
        .collect();
    let body = if interesting.is_empty() {
        all.lines().take(20).collect::<Vec<_>>().join("\n")
    } else {
        interesting
            .iter()
            .take(30)
            .copied()
            .collect::<Vec<_>>()
            .join("\n")
    };
    let state = if result.timed_out {
        "timeout".to_string()
    } else {
        format!("code {:?}", result.code)
    };
    let note = if interesting.is_empty() {
        "\nnote: wear / LBAs written non lisibles ici (droits insuffisants ?) \u{2014} /io suit au moins les ecritures du harness."
    } else {
        ""
    };
    let body = if body.trim().is_empty() {
        "(aucune donnee SMART lisible)"
    } else {
        body.trim()
    };
    format!("disque de {} ({state})\n{body}{note}", cfg.cwd.display())
}
