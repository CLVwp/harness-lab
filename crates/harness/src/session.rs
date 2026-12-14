//! Sessions persistees (JSONL append-only).
//!
//! Append-only parce que c'est le seul format qui survit a un crash au milieu
//! d'un tour : on relit ce qui a ete ecrit, et on ignore la derniere ligne
//! eventuellement incomplete. Une session = un fichier, un evenement = une ligne.
//!
//! La compaction et /clear reecrivent le fichier (via un fichier
//! temporaire puis rename) : c'est atomique, donc pas de session a moitie ecrasee.

use crate::tools::BashRecord;
use harness_core::types::{Message, Role, Usage};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    pub created_at: String,
    pub cwd: String,
    pub provider: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    #[serde(flatten)]
    pub meta: SessionMeta,
    pub bytes: u64,
    pub messages: usize,
    pub first_user: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BashLog {
    pub at: String,
    pub cmd: String,
    pub code: Option<i32>,
    // u64 et pas u128 : les enums serde a tag interne passent par un buffer de
    // contenu qui ne connait pas les entiers 128 bits (la ligne serait ignoree
    // a la relecture, en silence).
    pub ms: u64,
    pub out_bytes: usize,
    pub timed_out: bool,
}

impl From<BashRecord> for BashLog {
    fn from(record: BashRecord) -> Self {
        Self {
            at: now_iso(),
            cmd: record.cmd,
            code: record.code,
            // `as_millis` rend un `u128` : une conversion seche tronquerait une
            // duree de plus de 584 millions d'annees, mais surtout elle passerait
            // inapercue. On sature, et la contrainte u64 reste explicite.
            ms: u64::try_from(record.ms).unwrap_or(u64::MAX),
            out_bytes: record.out_bytes,
            timed_out: record.timed_out,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Record {
    Meta {
        id: String,
        created_at: String,
        cwd: String,
        provider: String,
        model: String,
    },
    Message {
        m: Message,
    },
    Usage {
        input: u64,
        output: u64,
    },
    Note {
        text: String,
    },
    Bash {
        b: BashLog,
    },
}

pub struct SessionStore {
    pub meta: SessionMeta,
    pub file: PathBuf,
    messages: Mutex<Vec<Message>>,
    usage: Mutex<Usage>,
    notes: Mutex<Vec<String>>,
    bash: Mutex<Vec<BashLog>>,
    /// Le buffer d'append : tout part en UN seul `append` par tour.
    pending: Mutex<Vec<u8>>,
}

impl SessionStore {
    pub fn create(dir: &Path, cwd: &str, provider: &str, model: &str) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let created_at = now_iso();
        let id = format!(
            "{}-{}",
            created_at
                .replace([':', '-'], "")
                .replace('T', "-")
                .replace('Z', ""),
            short_id()
        );
        // Le chemin est calcule AVANT `meta` : `id` part dans le `SessionMeta` et
        // le nom de fichier a besoin de la meme valeur. Construire le chemin en
        // premier evite un `.clone()` de la chaine.
        let file = dir.join(format!("{id}.jsonl"));
        let meta = SessionMeta {
            id,
            created_at,
            cwd: cwd.to_string(),
            provider: provider.to_string(),
            model: model.to_string(),
        };
        let store = Self {
            meta,
            file,
            messages: Mutex::new(Vec::new()),
            usage: Mutex::new(Usage::default()),
            notes: Mutex::new(Vec::new()),
            bash: Mutex::new(Vec::new()),
            pending: Mutex::new(Vec::new()),
        };
        let line = serde_json::to_string(&Record::Meta {
            id: store.meta.id.clone(),
            created_at: store.meta.created_at.clone(),
            cwd: store.meta.cwd.clone(),
            provider: store.meta.provider.clone(),
            model: store.meta.model.clone(),
        })?;
        let mut file = std::fs::File::create_new(&store.file)?;
        writeln!(file, "{line}")?;
        Ok(store)
    }

    /// Reouvre une session : la derniere ligne eventuellement incomplete est ignoree.
    pub fn open(dir: &Path, id: &str) -> std::io::Result<Self> {
        if id.is_empty() || id.contains(['/', '\\', ':']) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "identifiant de session invalide",
            ));
        }
        let file = dir.join(format!("{id}.jsonl"));
        // Une coupure au milieu d'un caractere UTF-8 ne condamne pas les
        // lignes precedentes : decoder chaque enregistrement separement.
        let raw = std::fs::read(&file)?;
        let mut meta: Option<SessionMeta> = None;
        let mut messages = Vec::new();
        let mut usage = Usage::default();
        let mut notes = Vec::new();
        let mut bash = Vec::new();
        for line in raw.split(|&byte| byte == b'\n') {
            let Ok(record) = serde_json::from_slice::<Record>(line) else {
                continue;
            };
            match record {
                Record::Meta {
                    id,
                    created_at,
                    cwd,
                    provider,
                    model,
                } => {
                    meta = Some(SessionMeta {
                        id,
                        created_at,
                        cwd,
                        provider,
                        model,
                    });
                }
                Record::Message { m } if m.role() != Role::System => messages.push(m),
                Record::Message { .. } => {}
                Record::Usage { input, output } => {
                    usage = Usage {
                        input_tokens: input,
                        output_tokens: output,
                    }
                }
                Record::Note { text } => notes.push(text),
                Record::Bash { b } => bash.push(b),
            }
        }
        let Some(meta) = meta else {
            return Err(std::io::Error::other("session sans metadonnees"));
        };
        Ok(Self {
            meta,
            file,
            messages: Mutex::new(messages),
            usage: Mutex::new(usage),
            notes: Mutex::new(notes),
            bash: Mutex::new(bash),
            // Apres un crash, le prochain evenement doit commencer sur sa propre ligne.
            pending: Mutex::new(if raw.ends_with(b"\n") {
                vec![]
            } else {
                vec![b'\n']
            }),
        })
    }

    pub fn messages(&self) -> Vec<Message> {
        self.messages.lock().expect("mutex").clone()
    }

    pub fn usage(&self) -> Usage {
        *self.usage.lock().expect("mutex")
    }

    pub fn bash_log(&self) -> Vec<BashLog> {
        self.bash.lock().expect("mutex").clone()
    }

    pub fn append_message(&self, message: Message) -> std::io::Result<()> {
        if message.role() == Role::System {
            return Ok(());
        }
        let record = Record::Message { m: message };
        self.queue(&record)?;
        if let Record::Message { m } = record {
            self.messages.lock().expect("mutex").push(m);
        }
        Ok(())
    }

    pub fn record_usage(&self, usage: Usage) {
        let mut current = self.usage.lock().expect("mutex");
        current.input_tokens += usage.input_tokens;
        current.output_tokens += usage.output_tokens;
        let snapshot = *current;
        // Le verrou est relache AVANT `queue` : `queue` prend celui de `pending`,
        // et tenir deux verrous laisse la place a un interblocage le jour ou un
        // troisieme chemin les prend dans l'autre ordre.
        drop(current);
        // Compteur en memoire deja a jour : une ecriture de journal qui echoue ne
        // doit pas faire echouer le tour. `Record::Usage` n'a que des `u64`, donc
        // la serialisation ne peut pas echouer en pratique.
        let _ = self.queue(&Record::Usage {
            input: snapshot.input_tokens,
            output: snapshot.output_tokens,
        });
    }

    pub fn add_note(&self, text: &str) -> std::io::Result<()> {
        self.notes.lock().expect("mutex").push(text.to_string());
        self.queue(&Record::Note {
            text: text.to_string(),
        })
    }

    pub fn record_bash(&self, record: BashRecord) {
        let log = BashLog::from(record);
        self.bash.lock().expect("mutex").push(log.clone());
        // Meme raison que `record_usage` : le journal ne doit pas faire echouer
        // le tour, et le clone est celui qui alimente les deux destinations.
        let _ = self.queue(&Record::Bash { b: log });
    }

    /// Serialise un evenement dans le buffer d'append.
    ///
    /// Une erreur de serialisation est remontee : l'ignorer ecrirait une ligne
    /// VIDE dans le JSONL, c'est-a-dire un evenement corrompu qu'aucun relecteur
    /// ne pourrait ni interpreter ni distinguer d'une ligne tronquee.
    fn queue(&self, record: &Record) -> std::io::Result<()> {
        let line = serde_json::to_string(record)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let mut pending = self.pending.lock().expect("mutex");
        pending.extend_from_slice(line.as_bytes());
        pending.push(b'\n');
        Ok(())
    }

    /// Un seul append par tour : compromis crash-safe / usure SSD.
    pub fn flush(&self) -> std::io::Result<()> {
        let mut pending = self.pending.lock().expect("mutex");
        if pending.is_empty() {
            return Ok(());
        }
        let mut file = std::fs::OpenOptions::new().append(true).open(&self.file)?;
        // Une ecriture partielle peut couper un caractere UTF-8. Garder les
        // octets restants, sans rejouer ceux que le fichier a deja acceptes.
        while !pending.is_empty() {
            match file.write(&pending) {
                Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
                Ok(n) => drop(pending.drain(..n)),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Reecriture atomique (compaction) : temporaire puis rename.
    pub fn rewrite(&self, mut messages: Vec<Message>) -> std::io::Result<()> {
        messages.retain(|m| m.role() != Role::System);
        let mut lines: Vec<String> = Vec::new();
        lines.push(serde_json::to_string(&Record::Meta {
            id: self.meta.id.clone(),
            created_at: self.meta.created_at.clone(),
            cwd: self.meta.cwd.clone(),
            provider: self.meta.provider.clone(),
            model: self.meta.model.clone(),
        })?);
        for message in &messages {
            lines.push(serde_json::to_string(&Record::Message {
                m: message.clone(),
            })?);
        }
        let usage = self.usage();
        lines.push(serde_json::to_string(&Record::Usage {
            input: usage.input_tokens,
            output: usage.output_tokens,
        })?);
        for note in self.notes.lock().expect("mutex").iter() {
            lines.push(serde_json::to_string(&Record::Note { text: note.clone() })?);
        }
        for bash in self.bash.lock().expect("mutex").iter() {
            lines.push(serde_json::to_string(&Record::Bash { b: bash.clone() })?);
        }
        let tmp = self.file.with_extension("jsonl.tmp");
        std::fs::write(&tmp, format!("{}\n", lines.join("\n")))?;
        std::fs::rename(&tmp, &self.file)?;
        self.pending.lock().expect("mutex").clear();
        *self.messages.lock().expect("mutex") = messages;
        Ok(())
    }

    pub fn list(dir: &Path) -> Vec<SessionMeta> {
        let mut out: Vec<SessionMeta> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
            .filter_map(|entry| {
                let file = std::fs::File::open(entry.path()).ok()?;
                let first = BufReader::new(file).lines().next()?.ok()?;
                match serde_json::from_str::<Record>(&first) {
                    Ok(Record::Meta {
                        id,
                        created_at,
                        cwd,
                        provider,
                        model,
                    }) if entry.file_name() == std::ffi::OsStr::new(&format!("{id}.jsonl")) => {
                        Some(SessionMeta {
                            id,
                            created_at,
                            cwd,
                            provider,
                            model,
                        })
                    }
                    _ => None,
                }
            })
            .collect();
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        out
    }

    // La colonne n'a besoin que du titre, pas du contenu complet des outils.
    pub fn first_user(dir: &Path, id: &str) -> Option<String> {
        let file = std::fs::File::open(dir.join(format!("{id}.jsonl"))).ok()?;
        for line in BufReader::new(file).lines() {
            if let Ok(Record::Message {
                m: Message::User { content },
            }) = serde_json::from_str(&line.ok()?)
            {
                return Some(
                    content
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(60)
                        .collect(),
                );
            }
        }
        None
    }

    pub fn inspect(dir: &Path) -> Vec<SessionInfo> {
        let mut out: Vec<SessionInfo> = Vec::new();
        for meta in Self::list(dir) {
            let file = dir.join(format!("{}.jsonl", meta.id));
            let Ok(raw) = std::fs::read(&file) else {
                continue;
            };
            let mut messages = 0usize;
            let mut first_user = None;
            for line in raw.split(|&byte| byte == b'\n') {
                if let Ok(Record::Message { m }) = serde_json::from_slice::<Record>(line) {
                    messages += 1;
                    if first_user.is_none()
                        && let Message::User { content } = &m
                    {
                        let flat = content.split_whitespace().collect::<Vec<_>>().join(" ");
                        first_user = Some(flat.chars().take(60).collect());
                    }
                }
            }
            out.push(SessionInfo {
                meta,
                bytes: raw.len() as u64,
                messages,
                first_user,
            });
        }
        out
    }
}

fn short_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{:x}", nanos & 0xffff_ffff)
}

fn now_iso() -> String {
    // Pas de dependance de date : on formate l'epoch en ISO 8601 UTC a la main.
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rem) = (seconds / 86_400, seconds % 86_400);
    let (hours, minutes, secs) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (year, month, day) = civil_from_days(i64::try_from(days).unwrap_or(i64::MAX));
    format!("{year:04}-{month:02}-{day:02}T{hours:02}:{minutes:02}:{secs:02}Z")
}

/// Algorithme de Howard Hinnant : jours depuis epoch -> (annee, mois, jour).
// Les `as` internes sont bornes par la construction de l'algorithme : `doe` est
// dans [0, 146096], `doy` dans [0, 365], `mp` dans [0, 11] et le mois dans [1, 12].
// Aucune de ces valeurs ne peut deborder de la cible.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::try_from(yoe).unwrap_or(0) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("harness-session-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("dir");
            Self(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn une_session_se_reecrit_et_se_relit() {
        let dir = Dir::new("base");
        let store = SessionStore::create(&dir.0, ".", "mock", "m").expect("create");
        assert_eq!(SessionStore::first_user(&dir.0, &store.meta.id), None);
        store
            .append_message(Message::user("bonjour le monde"))
            .expect("append");
        store
            .append_message(Message::assistant("salut"))
            .expect("append");
        store.record_usage(Usage {
            input_tokens: 10,
            output_tokens: 5,
        });
        store.record_bash(BashRecord {
            cmd: "cargo test".into(),
            code: Some(0),
            ms: 12,
            out_bytes: 3,
            timed_out: false,
        });
        store.flush().expect("flush");

        let reopened = SessionStore::open(&dir.0, &store.meta.id).expect("open");
        assert_eq!(
            SessionStore::first_user(&dir.0, &store.meta.id).as_deref(),
            Some("bonjour le monde")
        );
        assert_eq!(reopened.messages().len(), 2);
        assert_eq!(reopened.usage().input_tokens, 10);
        assert_eq!(
            reopened.bash_log().len(),
            1,
            "les commandes bash sont dans la session"
        );
        assert_eq!(reopened.bash_log()[0].cmd, "cargo test");
    }

    #[test]
    fn l_identifiant_est_le_meme_dans_le_meta_et_dans_le_nom_du_fichier() {
        // Le chemin est calcule AVANT `meta` pour eviter un clone de la chaine :
        // les deux doivent rester la meme valeur, sinon `open` ne retrouve plus
        // la session qu'on vient de creer.
        let dir = Dir::new("id-fichier");
        let store = SessionStore::create(&dir.0, ".", "mock", "m").expect("create");
        let stem = store
            .file
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .expect("un nom de fichier");
        assert_eq!(stem, store.meta.id);
        let nested = dir.0.join("nested");
        std::fs::create_dir(&nested).unwrap();
        assert!(SessionStore::open(&nested, &format!("../{stem}")).is_err());
    }

    #[test]
    fn une_duree_de_bash_hors_bornes_sature_au_lieu_de_tronquer() {
        // `as_millis()` rend un `u128` : le `as u64` precedent tronquait en
        // silence. On sature, ce qui reste lisible dans le journal.
        let log = BashLog::from(BashRecord {
            cmd: "sleep".into(),
            code: None,
            ms: u128::MAX,
            out_bytes: 0,
            timed_out: true,
        });
        assert_eq!(log.ms, u64::MAX);
    }

    #[test]
    fn une_derniere_ligne_incomplete_est_ignoree() {
        let dir = Dir::new("crash");
        let store = SessionStore::create(&dir.0, ".", "mock", "m").expect("create");
        store.append_message(Message::user("un")).expect("append");
        store.flush().expect("flush");
        // Simule un crash au milieu d'une ecriture.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&store.file)
            .expect("open file");
        file.write_all(b"{\"t\":\"message\",\"m\":{\"role\":\"use\xc3")
            .expect("write partiel");
        drop(file);

        let reopened = SessionStore::open(&dir.0, &store.meta.id).expect("open");
        assert_eq!(
            reopened.messages().len(),
            1,
            "la ligne tronquee est ignoree"
        );
        reopened.append_message(Message::user("deux")).unwrap();
        reopened.flush().unwrap();
        let saved = SessionStore::open(&dir.0, &store.meta.id).unwrap();
        assert_eq!(saved.messages()[1].content(), "deux");
        assert_eq!(SessionStore::inspect(&dir.0)[0].messages, 2);
    }

    #[test]
    fn failed_flush_preserves_pending_messages() {
        let dir = Dir::new("retry-flush");
        let store = SessionStore::create(&dir.0, ".", "mock", "m").unwrap();
        let backup = store.file.with_extension("bak");
        std::fs::rename(&store.file, &backup).unwrap();
        store.append_message(Message::user("à conserver")).unwrap();
        assert!(store.flush().is_err());
        std::fs::rename(backup, &store.file).unwrap();
        store.flush().unwrap();
        let saved = SessionStore::open(&dir.0, &store.meta.id).unwrap();
        assert_eq!(saved.messages(), vec![Message::user("à conserver")]);
    }

    #[test]
    fn inspect_donne_taille_nombre_de_messages_et_apercu() {
        let dir = Dir::new("inspect");
        let store = SessionStore::create(&dir.0, ".", "mock", "m").expect("create");
        store
            .append_message(Message::user("premier   prompt\nsur deux lignes"))
            .expect("append");
        store.flush().expect("flush");
        let infos = SessionStore::inspect(&dir.0);
        assert_eq!(infos.len(), 1);
        assert!(infos[0].bytes > 0);
        assert_eq!(
            infos[0].first_user.as_deref(),
            Some("premier prompt sur deux lignes")
        );
    }

    #[test]
    fn rewrite_est_atomique_et_remplace_les_messages() {
        let dir = Dir::new("rewrite");
        let store = SessionStore::create(&dir.0, ".", "mock", "m").expect("create");
        store
            .append_message(Message::user("vieux"))
            .expect("append");
        store
            .rewrite(vec![Message::system("sys"), Message::user("resume")])
            .expect("rewrite");
        store.append_message(Message::system("interne")).unwrap();
        store.flush().unwrap();
        let raw = std::fs::read_to_string(&store.file).unwrap();
        assert!(!raw.contains("\"system\""));
        let reopened = SessionStore::open(&dir.0, &store.meta.id).expect("open");
        assert_eq!(reopened.messages(), vec![Message::user("resume")]);
    }

    #[test]
    fn les_dates_sont_formatees_en_iso8601() {
        let stamp = now_iso();
        assert_eq!(stamp.len(), 20, "{stamp}");
        assert!(stamp.ends_with('Z'));
        assert_eq!(&stamp[4..5], "-");
        assert_eq!(&stamp[10..11], "T");
    }
}
