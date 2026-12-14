//! Les automatisations appartiennent a l'utilisateur, pas au depot ouvert.
//! Un simple clone ne doit pas installer de bots dans la session.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    pub theme: String,
    pub projects: BTreeMap<String, PathBuf>,
    pub global: BTreeMap<String, String>,
    pub local: BTreeMap<PathBuf, Project>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub skills: BTreeMap<String, String>,
    pub artifacts: BTreeMap<String, String>,
    pub workflows: BTreeMap<String, Vec<String>>,
    pub bots: BTreeMap<String, Bot>,
    pub hooks: BTreeMap<String, Hook>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Bot {
    #[serde(default)]
    pub skill: Option<String>,
    pub workflow: String,
    pub trigger: String,
    pub enabled: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Hook {
    pub event: String,
    pub action: String,
}

pub fn config_file() -> Result<PathBuf, String> {
    let home = std::env::var_os("HARNESS_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|p| PathBuf::from(p).join(".harness"))
        })
        .ok_or("Définir HARNESS_HOME pour enregistrer l'espace de travail")?;
    Ok(home.join("workspace.json"))
}

fn name(s: &str) -> Result<(), String> {
    if s.is_empty() || s.len() > 80 || !s.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c))
    {
        return Err("Nom attendu : lettres, chiffres, point, tiret ou _".into());
    }
    Ok(())
}

pub fn split(text: &str) -> (&str, &str) {
    text.trim()
        .split_once(char::is_whitespace)
        .map_or((text.trim(), ""), |(a, b)| (a, b.trim()))
}

pub fn check_event(event: &str) -> Result<(), String> {
    if matches!(event, "submit" | "done" | "error" | "clear" | "open") {
        return Ok(());
    }
    if let Some(("action" | "tool" | "artifact" | "workflow", value)) = event.split_once(':') {
        return name(value);
    }
    Err("Événement : submit, done, error, clear, open, tool:nom, artifact:nom, workflow:nom ou action:nom".into())
}

// Une seule execution cron pour le couple projet/bot, meme quand la TUI
// et le planificateur du systeme tournent ensemble. Le verrou vit avec le tour.
pub fn claim_cron(
    config: &Path,
    root: &Path,
    bot: &str,
    minute: u64,
) -> std::io::Result<Option<fs::File>> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    (root, bot).hash(&mut hash);
    let path = config.with_file_name(format!("cron-{:016x}.lock", hash.finish()));
    let mut file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
        Err(std::fs::TryLockError::Error(e)) => return Err(e),
    }
    let mut stamp = String::new();
    file.read_to_string(&mut stamp)?;
    if stamp == minute.to_string() {
        return Ok(None);
    }
    file.rewind()?;
    file.set_len(0)?;
    write!(file, "{minute}")?;
    Ok(Some(file))
}

impl Workspace {
    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read(path) {
            Ok(data) => {
                serde_json::from_slice(&data).map_err(|e| format!("{} : {e}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn update(
        &mut self,
        file: &Path,
        root: &Path,
        command: &str,
        args: &str,
    ) -> Result<(), String> {
        // Ne publier la nouvelle version en memoire qu'apres le renommage.
        fs::create_dir_all(file.parent().ok_or("Dossier absent")?).map_err(|e| e.to_string())?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(file.with_extension("lock"))
            .map_err(|e| e.to_string())?;
        lock.try_lock()
            .map_err(|e| format!("Configuration occupée : {e}"))?;
        let mut next = Self::load(file)?;
        next.edit(root, command, args)?;
        let data = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
        let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&tmp, data)
            .and_then(|_| fs::rename(tmp, file))
            .map_err(|e| e.to_string())?;
        *self = next;
        Ok(())
    }

    pub fn artifact(&self, root: &Path, key: &str) -> Option<&str> {
        if let Some(key) = key.strip_prefix("global:") {
            self.global.get(key)
        } else {
            self.local.get(root)?.artifacts.get(key)
        }
        .map(String::as_str)
    }

    fn edit(&mut self, root: &Path, command: &str, args: &str) -> Result<(), String> {
        if command == "/theme" {
            args.clone_into(&mut self.theme);
            return Ok(());
        }
        let (op, rest) = split(args);
        let (key, value) = split(rest);
        let global = command == "/artifact" && key.starts_with("global:");
        let key = if global { &key[7..] } else { key };
        name(key)?;
        let project = self.local.entry(root.to_owned()).or_default();
        let artifacts = if global {
            &mut self.global
        } else {
            &mut project.artifacts
        };
        if op == "rm" {
            let removed = match command {
                "/project" => self.projects.remove(key).is_some(),
                "/artifact" => artifacts.remove(key).is_some(),
                "/workflow" => {
                    if project.bots.values().any(|b| b.workflow == key) {
                        return Err("Supprimer d'abord les bots liés au workflow".into());
                    }
                    project.workflows.remove(key).is_some()
                }
                "/bot" => project.bots.remove(key).is_some(),
                "/skill" => {
                    if project
                        .bots
                        .values()
                        .any(|b| b.skill.as_deref() == Some(key))
                    {
                        return Err("Délier le skill avec /bot skill nom -".into());
                    }
                    project.skills.remove(key).is_some()
                }
                "/hook" => project.hooks.remove(key).is_some(),
                _ => false,
            };
            return removed
                .then_some(())
                .ok_or_else(|| format!("{key} introuvable"));
        }
        match (command, op) {
            ("/project", "add") => {
                let path = root.join(value).canonicalize().map_err(|e| e.to_string())?;
                if !path.is_dir() {
                    return Err("Dossier attendu".into());
                }
                self.projects.insert(key.into(), path);
            }
            ("/artifact", "set") if !value.is_empty() => {
                artifacts.insert(key.into(), value.into());
            }
            ("/workflow", "set") => {
                let steps: Vec<_> = value.split(" |> ").map(|s| s.trim().to_owned()).collect();
                if steps.len() > 16 || steps.iter().any(String::is_empty) {
                    return Err("Prévoir 1 à 16 étapes séparées par « |> »".into());
                }
                project.workflows.insert(key.into(), steps);
            }
            ("/skill", "set") if !value.is_empty() => {
                project.skills.insert(key.into(), value.into());
            }
            ("/bot", "skill") => {
                let bot = project.bots.get_mut(key).ok_or("Bot introuvable")?;
                bot.skill = if value == "-" {
                    None
                } else if project.skills.contains_key(value) {
                    Some(value.into())
                } else {
                    return Err("Skill introuvable · /skill".into());
                };
            }
            ("/bot", "set") => {
                let (flow, trigger) = split(value);
                if !project.workflows.contains_key(flow) {
                    return Err("Workflow introuvable".into());
                }
                match split(trigger) {
                    ("cron", spec) => {
                        cron_matches(spec, 0)?;
                    }
                    ("on", event) => check_event(event)?,
                    _ => return Err("/bot set nom workflow on événement | cron m h j M J".into()),
                }
                let existing = project.bots.get(key);
                project.bots.insert(
                    key.into(),
                    Bot {
                        workflow: flow.into(),
                        trigger: trigger.into(),
                        enabled: existing.is_none_or(|b| b.enabled),
                        skill: existing.and_then(|b| b.skill.clone()),
                    },
                );
            }
            ("/bot", "pause" | "start") => {
                project.bots.get_mut(key).ok_or("Bot introuvable")?.enabled = op == "start";
            }
            ("/hook", "set") => {
                let (event, action) = split(value);
                check_event(event)?;
                match split(action) {
                    ("notify", text) if !text.is_empty() => {}
                    ("save" | "emit", id) => name(id)?,
                    _ => return Err("Action : notify texte, save artefact ou emit nom".into()),
                }
                project.hooks.insert(
                    key.into(),
                    Hook {
                        event: event.into(),
                        action: action.into(),
                    },
                );
            }
            _ => return Err("Syntaxe incorrecte. Voir /help".into()),
        }
        Ok(())
    }
}

// Minute Unix en UTC. Les jours du mois et de semaine restreints sont
// alternatifs, comme dans cron. Le dimanche accepte aussi la valeur 7.
pub fn cron_matches(spec: &str, minute: u64) -> Result<bool, String> {
    let fields: Vec<_> = spec.split_whitespace().collect();
    if fields.len() != 5 {
        return Err("Cron UTC : minute heure jour mois jour-de-semaine".into());
    }
    let days = minute / 1440;
    let (_, month, day) = crate::session::civil_from_days(days as i64);
    let values = [
        minute % 60,
        minute / 60 % 24,
        day.into(),
        month.into(),
        (days + 4) % 7,
    ];
    let mut matched = [false; 5];
    for (i, (min, max)) in [(0, 59), (0, 23), (1, 31), (1, 12), (0, 7)]
        .into_iter()
        .enumerate()
    {
        let invalid = || format!("Champ cron invalide : {}", fields[i]);
        let number = |s: &str| s.parse::<u64>().map_err(|_| invalid());
        for item in fields[i].split(',') {
            let (range, step) = match item.split_once('/') {
                Some((range, step)) => (range, number(step)?),
                None => (item, 1),
            };
            let (lo, hi) = if range == "*" {
                (min, max)
            } else if let Some((a, b)) = range.split_once('-') {
                (number(a)?, number(b)?)
            } else {
                (
                    number(range)?,
                    if item.contains('/') {
                        max
                    } else {
                        number(range)?
                    },
                )
            };
            if lo < min || hi > max || lo > hi || step == 0 {
                return Err(invalid());
            }
            let hit = |n: u64| (lo..=hi).contains(&n) && (n - lo).is_multiple_of(step);
            matched[i] |= hit(values[i]) || (i == 4 && values[i] == 0 && hit(7));
        }
    }
    let date = if fields[2].starts_with('*') || fields[4].starts_with('*') {
        matched[2] && matched[4]
    } else {
        matched[2] || matched[4]
    };
    Ok(matched[0] && matched[1] && matched[3] && date)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cron_validates_all_fields_and_utc_boundaries() {
        assert!(cron_matches("*/15 8-10 * 1,3 1-5", 495).unwrap());
        assert!(!cron_matches("*/15 8-10 * 1,3 1-5", 496).unwrap());
        assert!(cron_matches("0 0 * * 7", 4320).unwrap());
        assert!(cron_matches("0 0 1 * 5", 0).unwrap());
        for bad in ["*/0 * * * *", "60 * * * *", "0 0 1", "1 5 * * 9"] {
            assert!(cron_matches(bad, 0).is_err());
        }
    }

    #[test]
    fn scopes_and_workflows_survive_restart() {
        let root = std::env::temp_dir().join(format!("studio-{}", std::process::id()));
        let file = root.join("workspace.json");
        let mut ws = Workspace::default();
        for (command, args) in [
            ("/artifact", "set a local"),
            ("/artifact", "set global:a partagé"),
            ("/workflow", "set audit analyser |> résumer"),
            ("/bot", "set jour audit cron 0 9 * * *"),
            ("/hook", "set rapport done save dernier"),
        ] {
            ws.update(&file, &root, command, args).unwrap();
        }
        let ws = Workspace::load(&file).unwrap();
        assert_eq!(ws.artifact(&root, "a"), Some("local"));
        assert_eq!(ws.artifact(&root.join("b"), "a"), None);
        assert_eq!(ws.artifact(&root.join("b"), "global:a"), Some("partagé"));
        assert_eq!(ws.local[&root].workflows["audit"].len(), 2);
        assert!(ws.local[&root].bots["jour"].enabled);
        let lease = claim_cron(&file, &root, "jour", 1).unwrap().unwrap();
        assert!(claim_cron(&file, &root, "jour", 2).unwrap().is_none());
        drop(lease);
        assert!(claim_cron(&file, &root, "jour", 1).unwrap().is_none());
        assert!(claim_cron(&file, &root, "jour", 2).unwrap().is_some());
        fs::remove_dir_all(root).unwrap();
    }
}
