//! Le studio multiplexe des moteurs independants. Seul le moteur touche l'agent.
use crate::app::{Action, App};
use crate::commands::COMMANDS;
use crate::config::AppConfig;
use crate::engine::{Engine, Out, short};
use crate::theme::{THEMES, Theme};
use harness::tools::ToolResult;
use harness::workspace::{Workspace, check_event, claim_cron, config_file, cron_matches, split};
use harness::{PermissionMode, SessionStore, StopReason};
use harness_core::providers::ProviderId;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{SystemTime, UNIX_EPOCH};

pub const PAGE_COMMANDS: [&str; 16] = [
    "/menu",
    "/tabs",
    "/sessions",
    "/project",
    "/artifact",
    "/workflow",
    "/hook",
    "/bot",
    "/settings",
    "/providers",
    "/skill",
    "/subagent",
    "/steps",
    "/theme",
    "/archives",
    "/model",
];
pub const PAGES: [&str; 16] = [
    "Commandes",
    "Onglets",
    "Sessions",
    "Projets",
    "Artefacts",
    "Workflows",
    "Hooks",
    "Bots",
    "Réglages",
    "Providers",
    "Skills",
    "Sous-agents",
    "Étapes",
    "Thèmes",
    "Archives",
    "Modèles",
];

pub struct Step {
    pub label: String,
    pub detail: String,
    pub raw: usize,
    pub mark: char,
}

pub struct Tab {
    pub timeline: Vec<Step>,
    last_active: bool,
    pub parent: Option<usize>,
    reply: Option<Sender<ToolResult>>,
    pub app: App,
    pub cfg: AppConfig,
    pub title: String,
    pub bot: Option<String>,
    engine: Engine,
    approval: Option<Sender<bool>>,
    /// Escalade de permissions demandée par le modèle : on attend le y/n de
    /// l'utilisateur avant de lancer le sous-agent.
    delegation: Option<(String, PermissionMode, Sender<ToolResult>)>,
    last: String,
    flow: Option<String>,
    total: usize,
    steps: VecDeque<String>,
    pub failed: bool,
    stopped: bool,
    cron: Option<std::fs::File>,
}

impl Drop for Tab {
    fn drop(&mut self) {
        self.engine.abort();
        self.engine.shutdown();
    }
}

impl Tab {
    fn new(cfg: AppConfig) -> Self {
        Self::start(cfg, true)
    }

    fn start(cfg: AppConfig, delegate: bool) -> Self {
        let mut app = App::new(80, 1);
        app.set_root(cfg.cwd.clone());
        app.status = cfg.label();
        Self {
            timeline: Vec::new(),
            last_active: false,
            parent: None,
            reply: None,
            engine: Engine::start(cfg.clone(), delegate),
            cfg,
            app,
            title: "Brouillon".into(),
            approval: None,
            delegation: None,
            last: String::new(),
            bot: None,
            flow: None,
            total: 0,
            steps: VecDeque::new(),
            failed: false,
            stopped: false,
            cron: None,
        }
    }

    fn prompt(&mut self, text: String) {
        if self.stopped {
            self.error("Moteur arrêté · ouvrir une nouvelle session");
            return;
        }
        if self.title == "Brouillon" {
            self.title = short(&text, 28);
        }
        self.app.set_busy(true);
        if self.flow.is_none() {
            self.app.anchor = None;
        }
        self.app.scroll = 0;
        self.engine.prompt(text);
    }

    fn next_step(&mut self) {
        if let Some(step) = self.steps.pop_front() {
            let flow = self.flow.as_deref().unwrap_or_default();
            let total = self.total;
            let number = total - self.steps.len();
            self.timeline.push(Step {
                label: format!("{flow} · {number}/{total}"),
                detail: short(&step, 44),
                raw: self.app.transcript.next_raw_line(),
                mark: '▶',
            });
            self.app
                .push_line(&format!("\n  ◇ {flow} · étape {number}/{total}\n"));
            self.prompt(step.replace("{{last}}", &self.last));
        }
    }

    fn error(&mut self, text: &str) {
        self.failed = true;
        self.app.push_line(&format!("\n  ✗ {text}\n"));
        self.app.scroll = 0;
    }
}

pub struct Entry {
    pub label: String,
    pub detail: String,
    pub command: String,
}

pub struct Menu {
    pub page: usize,
    pub query: String,
    pub selected: usize,
    pub entries: Vec<Entry>,
}

impl Menu {
    pub fn filtered(&self) -> impl Iterator<Item = &Entry> {
        let query = self.query.to_lowercase();
        self.entries.iter().filter(move |e| {
            query.is_empty()
                || e.label.to_lowercase().contains(&query)
                || e.detail.to_lowercase().contains(&query)
        })
    }
}

/// Detection des modeles en cours : le thread renvoie les noms ou une erreur.
type Discovery = Receiver<(ProviderId, Result<Vec<String>, String>)>;

pub struct Studio {
    pub sidebar: Option<bool>,
    pub tree: Rect,
    pub tree_offset: Option<usize>,
    pub tree_max: usize,
    pub recent: Vec<(String, String)>,
    pub connection: Option<(AppConfig, String)>,
    /// Modeles decouverts pendant la session, par provider. Jamais la cle.
    pub models: Vec<(ProviderId, Vec<String>)>,
    /// Detection en cours : un thread interroge le provider, l'UI reste libre.
    discovery: Option<Discovery>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub menu: Option<Menu>,
    pub hits: Vec<(Rect, String)>,
    pub chat: Rect,
    pub workspace: Workspace,
    file: Option<PathBuf>,
    minute: u64,
    pub quit: bool,
}

fn skill_prompt(text: &str, input: &str) -> String {
    if text.contains("{{input}}") {
        text.replace("{{input}}", input)
    } else {
        format!("{text}\n\n{input}")
    }
}

/// Modeles deja decouverts pour un provider. Fonction libre plutôt que
/// methode : elle emprunte seulement `models`, pas tout le Studio, qui est
/// deja emprunte par l'onglet en cours.
fn known_models(models: &[(ProviderId, Vec<String>)], id: ProviderId) -> &[String] {
    models
        .iter()
        .find(|(provider, _)| *provider == id)
        .map_or(&[], |(_, models)| models.as_slice())
}

/// `/subagent [mode] mission` : un premier mot qui est un mode exact change les
/// permissions du sous-agent, sinon tout est la mission. Les alias flous de
/// `PermissionMode::parse` (`plan`, `yolo`...) ne sont pas pris ici : « plan »
/// peut commencer une mission.
fn subagent_args(args: &str, parent: PermissionMode) -> (PermissionMode, &str) {
    let args = args.trim();
    let (word, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
    let mode = match word {
        "read-only" | "default" | "accept" | "auto" => PermissionMode::parse(word),
        "inherit" => Some(parent),
        _ => None,
    };
    match mode {
        Some(mode) => (mode, rest.trim()),
        None => (PermissionMode::ReadOnly, args),
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 60
}

/// L'ordonnanceur du systeme appelle --tick une fois par minute. La session
/// source ne sert qu'a porter le projet, elle ne doit pas creer de journal.
pub fn headless(mut cfg: AppConfig, trigger: &str) -> Result<(), String> {
    let file = config_file()?;
    let workspace = Workspace::load(&file)?;
    cfg.cwd = cfg.cwd.canonicalize().map_err(|e| e.to_string())?;
    let persist = cfg.persist;
    cfg.persist = false;
    let mut studio = Studio::from_tab(Tab::new(cfg), Some(file), workspace);
    studio.tabs[0].cfg.persist = persist;
    let minute = now();
    if trigger.is_empty() {
        studio.minute = minute.saturating_sub(1);
        studio.schedule(minute);
    } else {
        studio.fire(0, trigger, "");
    }
    // Une invocation traite uniquement son declencheur, meme si un workflow
    // franchit la minute suivante.
    studio.minute = u64::MAX;
    while studio.tabs.iter().any(|t| t.app.busy) {
        studio.drain();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    for (index, tab) in studio.tabs.iter().enumerate() {
        if tab.failed {
            eprintln!("{}\n{}", tab.title, tab.app.transcript.lines().join("\n"));
        } else if index != 0 {
            println!("{}\n{}", tab.title, tab.last);
        }
    }
    if studio.tabs.iter().any(|t| t.failed) {
        return Err("Une automatisation a échoué".into());
    }
    Ok(())
}

impl Studio {
    pub fn theme(&self) -> &'static Theme {
        self.menu
            .as_ref()
            .filter(|m| m.page == 13)
            .and_then(|m| m.filtered().nth(m.selected))
            .and_then(|e| Theme::find(&e.label))
            .or_else(|| Theme::find(&self.workspace.theme))
            .unwrap_or(&THEMES[0])
    }
    pub fn new(mut cfg: AppConfig) -> Self {
        if let Ok(path) = cfg.cwd.canonicalize() {
            cfg.cwd = path;
        }
        let mut tab = Tab::new(cfg);
        let (file, workspace) =
            match config_file().and_then(|path| Workspace::load(&path).map(|w| (path, w))) {
                Ok((path, w)) => (Some(path), w),
                Err(error) => {
                    tab.error(&error);
                    (None, Workspace::default())
                }
            };
        let mut studio = Self::from_tab(tab, file, workspace);
        studio.load_recent();
        studio.fire(0, "open", "");
        studio
    }

    fn from_tab(tab: Tab, file: Option<PathBuf>, workspace: Workspace) -> Self {
        Self {
            sidebar: None,
            tree: Rect::default(),
            tree_offset: None,
            tree_max: 0,
            recent: Vec::new(),
            tabs: vec![tab],
            connection: None,
            models: Vec::new(),
            discovery: None,
            active: 0,
            menu: None,
            hits: Vec::new(),
            chat: Rect::default(),
            file,
            workspace,
            minute: now(),
            quit: false,
        }
    }

    fn load_recent(&mut self) {
        self.recent.clear();
        let cfg = &self.tabs[self.active].cfg;
        if cfg.persist {
            self.recent = SessionStore::list(&cfg.session_dir)
                .into_iter()
                .filter(|m| cfg.owns_session(&m.cwd))
                .filter_map(|m| Some((SessionStore::first_user(&cfg.session_dir, &m.id)?, m.id)))
                .take(12)
                .collect();
        }
    }

    fn store_models(&mut self, id: ProviderId, models: Vec<String>) {
        match self.models.iter_mut().find(|(provider, _)| *provider == id) {
            Some((_, slot)) => *slot = models,
            None => self.models.push((id, models)),
        }
    }

    /// Interroge le provider dans un thread : une API muette ne fige pas l'UI,
    /// et seuls les noms de modeles reviennent par le canal.
    fn discover(&mut self, cfg: &AppConfig) {
        let profile = cfg.provider.clone();
        let id = profile.id;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result =
                harness_core::providers::list_models(&profile).map_err(|error| error.message);
            let _ = tx.send((id, result));
        });
        self.discovery = Some(rx);
    }

    fn focus(&mut self, index: usize) {
        self.tree_offset = None;
        let changed = self.tabs[self.active].cfg.cwd != self.tabs[index].cfg.cwd;
        self.active = index;
        let parent = self.tabs[index].parent.unwrap_or(index);
        if self.tabs[parent].bot.is_none() {
            let root = self.tabs[parent].cfg.cwd.clone();
            for (i, t) in self.tabs.iter_mut().enumerate() {
                if t.cfg.cwd == root {
                    t.last_active = i == parent;
                }
            }
        }
        if changed {
            self.load_recent();
        }
    }

    pub fn project_tabs(&self) -> Vec<usize> {
        let root = &self.tabs[self.active].cfg.cwd;
        let mut tabs = Vec::new();
        for (i, t) in self.tabs.iter().enumerate() {
            if t.cfg.cwd == *root && t.parent.is_none() {
                tabs.push(i);
                tabs.extend(
                    self.tabs
                        .iter()
                        .enumerate()
                        .filter(|(_, child)| child.parent == Some(i))
                        .map(|(n, _)| n),
                );
            }
        }
        tabs
    }

    fn menu(&mut self, page: usize) {
        let tab = &self.tabs[self.active];
        let root = &tab.cfg.cwd;
        let active_model = tab.cfg.model();
        let mut entries = Vec::new();
        let mut add = |label: &str, detail: &str, command: String| {
            entries.push(Entry {
                label: label.into(),
                detail: short(detail, 85),
                command,
            });
        };
        let local = self.workspace.local.get(root);
        match page {
            0 => {
                for (usage, desc) in COMMANDS {
                    let (cmd, arg) = split(usage);
                    let text = if arg.starts_with('<') || cmd == "/mode" {
                        format!("{cmd} ")
                    } else {
                        cmd.into()
                    };
                    add(cmd, desc, text);
                }
            }
            1 => {
                for i in self.project_tabs() {
                    let t = &self.tabs[i];
                    add(&t.title, &t.cfg.label(), format!("/tabs {}", i + 1));
                }
            }
            2 | 14 => {
                let archived = page == 14;
                let dir = if archived {
                    tab.cfg.session_dir.join("archive")
                } else {
                    tab.cfg.session_dir.clone()
                };
                if tab.cfg.persist {
                    for session in SessionStore::inspect(&dir) {
                        if !tab.cfg.owns_session(&session.meta.cwd) || session.messages == 0 {
                            continue;
                        }
                        add(
                            session.first_user.as_deref().unwrap_or("Sans titre"),
                            &format!(
                                "{} · {} msg",
                                session.meta.created_at.get(..10).unwrap_or_default(),
                                session.messages
                            ),
                            format!(
                                "{} {}",
                                if archived { "restore" } else { "/resume" },
                                session.meta.id
                            ),
                        );
                    }
                }
                if archived {
                    add(
                        "← Sessions",
                        "Revenir aux conversations",
                        "/sessions".into(),
                    );
                } else {
                    add(
                        "Archives ›",
                        "Restaurer une conversation",
                        "/archives".into(),
                    );
                }
            }
            3 => {
                add(
                    "Parcourir les dossiers",
                    "Choisir une nouvelle racine",
                    "/project browse .".into(),
                );
                add(
                    "+ Ouvrir un dossier",
                    "chemin absolu ou relatif au projet",
                    "/project cd ".into(),
                );
                add(
                    "+ Enregistrer un projet",
                    "nom [dossier] · dossier courant par défaut",
                    "/project add ".into(),
                );
                let mut seen = BTreeSet::new();
                for (i, t) in self.tabs.iter().enumerate() {
                    let path = &t.cfg.cwd;
                    if self.workspace.projects.values().any(|p| p == path) || !seen.insert(path) {
                        continue;
                    }
                    let index = self
                        .tabs
                        .iter()
                        .position(|other| other.cfg.cwd == *path && other.last_active)
                        .unwrap_or(i);
                    add(
                        &format!(
                            "{} {}",
                            if path == root { "●" } else { "○" },
                            path.file_name()
                                .unwrap_or(path.as_os_str())
                                .to_string_lossy()
                        ),
                        &path.display().to_string(),
                        format!("/tabs {}", index + 1),
                    );
                }
                for (key, path) in &self.workspace.projects {
                    add(
                        &format!("{} {key}", if path == root { "●" } else { "○" }),
                        &path.display().to_string(),
                        format!("/project open {key}"),
                    );
                }
            }
            4 => {
                add("+ Artefact du projet", "nom texte", "/artifact set ".into());
                add(
                    "+ Artefact global",
                    "nom texte",
                    "/artifact set global: ".into(),
                );
                add(
                    "Enregistrer la réponse",
                    "nom ou global:nom",
                    "/artifact save ".into(),
                );
                if let Some(p) = local {
                    for (k, v) in &p.artifacts {
                        add(k, v, format!("/artifact show {k}"));
                    }
                }
                for (k, v) in &self.workspace.global {
                    add(
                        &format!("global:{k}"),
                        v,
                        format!("/artifact show global:{k}"),
                    );
                }
            }
            5 => {
                if !tab.timeline.is_empty() {
                    add(
                        "Étapes de la session",
                        "Alt+↑/↓ · parcourir",
                        "/steps".into(),
                    );
                }
                add(
                    "+ Nouveau workflow",
                    "nom étape 1 |> étape 2",
                    "/workflow set ".into(),
                );
                if let Some(p) = local {
                    for (k, v) in &p.workflows {
                        add(k, &v.join(" → "), format!("/workflow run {k}"));
                    }
                }
            }
            6 => {
                add(
                    "+ Nouveau hook",
                    "nom événement notify|save|emit valeur",
                    "/hook set ".into(),
                );
                add("Déclencher une action", "nom [texte]", "/emit ".into());
                if let Some(p) = local {
                    for (k, h) in &p.hooks {
                        add(
                            k,
                            &format!("{} → {}", h.event, h.action),
                            format!("/hook set {k} {} {} ", h.event, h.action),
                        );
                    }
                }
            }
            8 => {
                add("Thème", self.theme().name, "/theme".into());
                add("Provider actif", &tab.cfg.label(), "/providers".into());
                add("Modèle · nouvel onglet", &tab.cfg.model(), "/model ".into());
                for mode in PermissionMode::all() {
                    let mark = if mode == tab.cfg.mode { "●" } else { "○" };
                    add(
                        &format!("{mark} {}", mode.as_str()),
                        mode.info(),
                        format!("/mode {}", mode.as_str()),
                    );
                }
                for (field, label, current) in [
                    ("steps", "Étapes max.", tab.cfg.max_steps.to_string()),
                    ("budget", "Contexte", tab.cfg.context_budget.to_string()),
                    (
                        "output",
                        "Sortie outil",
                        tab.cfg.max_output_chars.to_string(),
                    ),
                ] {
                    add(
                        label,
                        &format!("{current} · nouvel onglet"),
                        format!("/settings {field} "),
                    );
                }
            }
            9 => {
                for id in ProviderId::ALL {
                    let profile = if id == tab.cfg.provider.id {
                        tab.cfg.provider.clone()
                    } else {
                        AppConfig::profile(id)
                    };
                    let status = if id == tab.cfg.provider.id {
                        "actif"
                    } else if matches!(id, ProviderId::Ollama | ProviderId::Mock) {
                        "local"
                    } else if profile.api_key.is_some() {
                        "clé détectée"
                    } else {
                        "connecter"
                    };
                    add(
                        id.as_str(),
                        &format!(
                            "{status} · {}",
                            profile.model.as_deref().unwrap_or(id.default_model())
                        ),
                        format!("/providers {}", id.as_str()),
                    );
                }
                let detected: Vec<String> =
                    known_models(&self.models, tab.cfg.provider.id).to_vec();
                for model in &detected {
                    add(
                        &format!("↳ {model}"),
                        "modèle détecté · ouvrir un onglet",
                        format!("/model {model}"),
                    );
                }
                if detected.is_empty() {
                    add(
                        "Détecter les modèles",
                        "interroge le provider choisi",
                        "/model".into(),
                    );
                }
            }
            10 => {
                add(
                    "+ Nouveau skill",
                    "nom instructions avec {{input}}",
                    "/skill set ".into(),
                );
                if let Some(p) = local {
                    for (name, text) in &p.skills {
                        add(name, text, format!("/skill run {name} "));
                    }
                }
            }
            11 => {
                let parent = tab.parent.unwrap_or(self.active);
                if tab.parent.is_none() && tab.bot.is_none() {
                    add(
                        "+ Déléguer",
                        "Mission · lecture seule par défaut",
                        "/subagent ".into(),
                    );
                }
                add(
                    &format!("↑ {}", self.tabs[parent].title),
                    "Session principale",
                    format!("/tabs {}", parent + 1),
                );
                for (n, t) in self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.parent == Some(parent))
                {
                    add(
                        &t.title,
                        if t.app.busy {
                            "En cours"
                        } else if t.failed {
                            "Interrompu"
                        } else {
                            "Terminé"
                        },
                        format!("/tabs {}", n + 1),
                    );
                }
            }
            7 => {
                add(
                    "+ Nouveau bot",
                    "nom workflow cron m h j M J  ou  on événement",
                    "/bot set ".into(),
                );
                if let Some(p) = local {
                    for (k, b) in &p.bots {
                        let op = if b.enabled { "pause" } else { "start" };
                        add(
                            &format!("{} {k}", if b.enabled { "●" } else { "Ⅱ" }),
                            &format!("{} · {} · lancer", b.workflow, b.trigger),
                            format!("/bot run {k}"),
                        );
                        add(
                            &format!("Skill · {k}"),
                            b.skill
                                .as_deref()
                                .unwrap_or("nom du skill ou - pour délier"),
                            format!("/bot skill {k} "),
                        );
                        add(
                            if b.enabled { "Suspendre" } else { "Activer" },
                            k,
                            format!("/bot {op} {k}"),
                        );
                    }
                }
            }
            12 => {
                add(
                    "↓ Suivre la conversation",
                    "Retour en bas",
                    "/steps 0".into(),
                );
                for (i, step) in tab.timeline.iter().enumerate() {
                    add(
                        &format!("{} {}", step.mark, step.label),
                        &step.detail,
                        format!("/steps {}", i + 1),
                    );
                }
            }
            13 => {
                for theme in THEMES.iter() {
                    add(
                        theme.name,
                        theme.description,
                        format!("/theme {}", theme.name),
                    );
                }
            }
            15 => {
                let known = known_models(&self.models, tab.cfg.provider.id);
                if known.is_empty() {
                    add(
                        "Détecter les modèles",
                        if self.discovery.is_some() {
                            "détection en cours…"
                        } else {
                            "interroge le provider choisi"
                        },
                        "/model".into(),
                    );
                }
                for model in known {
                    add(
                        &format!("{} {model}", if *model == active_model { "●" } else { "○" }),
                        "modèle · Entrée ouvre un onglet",
                        format!("/model {model}"),
                    );
                }
            }
            _ => unreachable!("rubrique inconnue"),
        }
        let selected = if page == 13 {
            THEMES
                .iter()
                .position(|t| t.name == self.workspace.theme)
                .unwrap_or_default()
        } else if page == 15 {
            entries
                .iter()
                .position(|e| e.command == format!("/model {active_model}"))
                .unwrap_or_default()
        } else {
            0
        };
        self.menu = Some(Menu {
            page,
            entries,
            query: String::new(),
            selected,
        });
    }

    // Parcourir un chemin ne doit créer ni moteur ni journal de session.
    fn browse(&mut self, path: PathBuf) -> Result<(), String> {
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        let mut dirs = std::fs::read_dir(&path)
            .map_err(|e| e.to_string())?
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect::<Vec<_>>();
        dirs.sort();
        let mut entries = vec![Entry {
            label: "✓ Ouvrir ici".into(),
            detail: path.display().to_string(),
            command: format!("/project cd {}", path.display()),
        }];
        if let Some(parent) = path.parent() {
            entries.push(Entry {
                label: "↑ Dossier parent".into(),
                detail: parent.display().to_string(),
                command: format!("/project browse {}", parent.display()),
            });
        }
        for dir in dirs {
            entries.push(Entry {
                label: format!(
                    "› {}",
                    dir.file_name().unwrap_or_default().to_string_lossy()
                ),
                detail: String::new(),
                command: format!("/project browse {}", dir.display()),
            });
        }
        self.menu = Some(Menu {
            page: 3,
            query: String::new(),
            selected: 0,
            entries,
        });
        Ok(())
    }

    fn choose(&mut self) {
        let Some(menu) = self.menu.take() else { return };
        let Some(entry) = menu.filtered().nth(menu.selected) else {
            return;
        };
        if let Some(id) = entry.command.strip_prefix("restore ") {
            self.manage_session(id, true, false);
        } else if let Some(id) = entry.command.strip_prefix("delete ") {
            self.manage_session(id, menu.page == 14, true);
        } else if entry.command.ends_with(' ') {
            self.prefill(
                if entry.command.ends_with(": ") {
                    entry.command.trim_end()
                } else {
                    &entry.command
                },
                &entry.detail,
            );
        } else {
            self.submit(&entry.command);
        }
    }

    fn prefill(&mut self, text: &str, hint: &str) {
        let app = &mut self.tabs[self.active].app;
        if !app.input.is_empty() {
            app.history.push(app.input_string());
        }
        app.input.clear();
        app.cursor = 0;
        app.paste(text);
        app.set_notice(hint);
    }

    // Les modifications passent par la saisie ordinaire : l'utilisateur voit
    // l'action exacte et peut la corriger avant d'appuyer sur Entree.
    fn menu_action(&mut self, action: char) {
        let Some(menu) = &self.menu else { return };
        let Some(entry) = menu.filtered().nth(menu.selected) else {
            return;
        };
        let (cmd, args) = split(&entry.command);
        if matches!(menu.page, 2 | 14) && matches!(cmd, "/resume" | "restore") {
            let archived = menu.page == 14;
            let id = args.to_owned();
            if action == 'a' {
                self.manage_session(&id, archived, false);
            } else if action == 'd' {
                self.menu = Some(Menu {
                    page: menu.page,
                    selected: 0,
                    query: String::new(),
                    entries: vec![
                        Entry {
                            label: "Annuler".into(),
                            detail: entry.label.clone(),
                            command: PAGE_COMMANDS[menu.page].into(),
                        },
                        Entry {
                            label: "Supprimer définitivement".into(),
                            detail: id.clone(),
                            command: format!("delete {id}"),
                        },
                    ],
                });
            }
            return;
        }
        let (op, rest) = split(args);
        if menu.page == 3 && (cmd != "/project" || op != "open") {
            return;
        }
        let (key, _) = split(rest);
        if key.is_empty() || !matches!(menu.page, 3..=7 | 10) || entry.label.starts_with('+') {
            return;
        }
        let root = &self.tabs[self.active].cfg.cwd;
        let project = self.workspace.local.get(root);
        let text = match (action, cmd, op) {
            ('d', _, _) => format!("{cmd} rm {key}"),
            ('u', "/artifact", _) => format!("/artifact use {key} "),
            ('e', "/artifact", _) => {
                let Some(value) = self.workspace.artifact(root, key) else {
                    return;
                };
                if value.contains(['\n', '\r']) {
                    self.menu = None;
                    self.tabs[self.active]
                        .app
                        .set_notice("Texte multiligne · utiliser /artifact save pour remplacer");
                    return;
                }
                format!("/artifact set {key} {value}")
            }
            ('e', "/project", _) => format!(
                "/project add {key} {}",
                self.workspace.projects[key].display()
            ),
            ('e', "/hook", _) => entry.command.trim().to_owned(),
            ('e', "/skill", _) => {
                let Some(text) = project.and_then(|p| p.skills.get(key)) else {
                    return;
                };
                format!("/skill set {key} {text}")
            }
            ('e', "/workflow", _) => {
                let Some(steps) = project.and_then(|p| p.workflows.get(key)) else {
                    return;
                };
                format!("/workflow set {key} {}", steps.join(" |> "))
            }
            ('e', "/bot", _) => {
                let Some(bot) = project.and_then(|p| p.bots.get(key)) else {
                    return;
                };
                format!("/bot set {key} {} {}", bot.workflow, bot.trigger)
            }
            _ => return,
        };
        self.menu = None;
        self.prefill(&text, "Entrée pour valider · Échap pour annuler");
    }

    fn manage_session(&mut self, id: &str, archived: bool, delete: bool) {
        self.menu = None;
        match self.change_session(id, archived, delete) {
            Ok(()) => {
                self.load_recent();
                self.tabs[self.active].app.set_notice(if delete {
                    "Session supprimée"
                } else if archived {
                    "Session restaurée"
                } else {
                    "Session archivée"
                });
                self.menu(if archived && delete { 14 } else { 2 });
            }
            Err(error) => self.tabs[self.active].app.set_notice(error),
        }
    }

    fn change_session(&mut self, id: &str, archived: bool, delete: bool) -> Result<(), String> {
        let cfg = &self.tabs[self.active].cfg;
        let archive = cfg.session_dir.join("archive");
        let (source, target) = if archived {
            (&archive, &cfg.session_dir)
        } else {
            (&cfg.session_dir, &archive)
        };
        let store = SessionStore::open(source, id).map_err(|e| e.to_string())?;
        if !cfg.persist || store.meta.id != id || !cfg.owns_session(&store.meta.cwd) {
            return Err("Session hors du projet".into());
        }
        let open = self
            .tabs
            .iter()
            .position(|t| t.cfg.session_dir == *source && t.cfg.session.as_deref() == Some(id));
        if let Some(i) = open {
            self.can_close(i)?;
            if !self.tabs[i].app.input.is_empty() {
                return Err("Brouillon présent · vider la saisie avant de fermer".into());
            }
        }
        if delete {
            std::fs::remove_file(store.file).map_err(|e| e.to_string())?;
        } else {
            let destination = target.join(format!("{id}.jsonl"));
            if destination.exists() {
                return Err("Une session de même identifiant existe déjà".into());
            }
            std::fs::create_dir_all(target)
                .and_then(|()| std::fs::rename(store.file, destination))
                .map_err(|e| e.to_string())?;
        }
        if let Some(i) = open {
            self.remove_tab(i, true);
        }
        Ok(())
    }

    fn can_close(&self, i: usize) -> Result<(), String> {
        if self.tabs[i].app.busy {
            return Err("Interrompre ce tour avant de fermer".into());
        }
        if self.tabs.iter().any(|t| t.parent == Some(i)) {
            return Err("Fermer d'abord les sous-agents · F12".into());
        }
        Ok(())
    }

    fn remove_tab(&mut self, i: usize, keep_project: bool) {
        let old = self.tabs.remove(i);
        for t in &mut self.tabs {
            if let Some(parent) = &mut t.parent
                && *parent > i
            {
                *parent -= 1;
            }
        }
        if self.active != i {
            if self.active > i {
                self.active -= 1;
            }
        } else if let Some(next) = old.parent.or_else(|| {
            self.tabs
                .iter()
                .position(|t| t.cfg.cwd == old.cfg.cwd && t.parent.is_none())
        }) {
            self.active = next;
        } else if keep_project {
            let mut cfg = old.cfg.clone();
            cfg.session = None;
            self.tabs.push(Tab::new(cfg));
            self.active = self.tabs.len() - 1;
        } else {
            self.active = i.min(self.tabs.len() - 1);
        }
        self.focus(self.active);
    }

    fn open(&mut self, mut cfg: AppConfig, id: Option<String>) -> Result<(), String> {
        if let Some(ref id) = id
            && let Some(i) = self.tabs.iter().position(|tab| {
                tab.cfg.session_dir == cfg.session_dir && tab.cfg.session.as_ref() == Some(id)
            })
        {
            self.focus(i);
            return Ok(());
        }
        if self.tabs.len() >= 32 {
            return Err("32 onglets ouverts · /close pour libérer une place".into());
        }
        cfg.session = id;
        self.tabs.push(Tab::new(cfg));
        self.focus(self.tabs.len() - 1);
        self.fire(self.active, "open", "");
        Ok(())
    }

    fn edit(&mut self, index: usize, cmd: &str, args: &str) -> Result<(), String> {
        let file = self.file.as_deref().ok_or("Configuration indisponible")?;
        self.workspace
            .update(file, &self.tabs[index].cfg.cwd, cmd, args)?;
        self.tabs[index].app.set_notice("Enregistré");
        Ok(())
    }

    fn submit(&mut self, line: &str) {
        if let Err(e) = self.dispatch(line) {
            self.tabs[self.active].error(&e);
        }
    }

    fn dispatch(&mut self, line: &str) -> Result<(), String> {
        let i = self.active;
        let tab = &mut self.tabs[i];
        let (cmd, args) = split(line);
        let (op, rest) = split(args);
        let (key, value) = split(rest);
        let root = &tab.cfg.cwd;
        if args.is_empty()
            && let Some(page) = PAGE_COMMANDS.iter().position(|&s| s == cmd)
        {
            // `/model` sans argument ouvre la liste ; si elle est vide, la
            // detection part maintenant et la liste se remplira a l'arrivee.
            if cmd == "/model" && self.discovery.is_none() {
                let id = self.tabs[self.active].cfg.provider.id;
                if known_models(&self.models, id).is_empty() {
                    let cfg = self.tabs[self.active].cfg.clone();
                    self.discover(&cfg);
                }
            }
            self.menu(page);
            return Ok(());
        }
        match cmd {
            "/theme" => {
                let theme = Theme::find(args).ok_or("Thème introuvable · /theme")?;
                self.edit(i, cmd, theme.name)?;
            }
            "/sidebar" => {
                self.sidebar = Some(self.tree.is_empty());
                tab.app.selection = None;
            }
            "/steps" => {
                self.tree_offset = None;
                let n = args
                    .parse::<usize>()
                    .map_err(|_| "Numéro d'étape attendu")?;
                tab.app.anchor = if n == 0 {
                    None
                } else {
                    Some(tab.timeline.get(n - 1).ok_or("Étape introuvable")?.raw)
                };
                tab.app.selection = None;
                tab.app.scroll = 0;
            }
            "/exit" | "/quit" => self.quit = true,
            "/new" => {
                if tab.cfg.session.is_none()
                    && !tab.app.busy
                    && tab.app.input.is_empty()
                    && tab.app.transcript.len() == 1
                    && tab.parent.is_none()
                    && tab.bot.is_none()
                    && !tab.stopped
                {
                    tab.app.set_notice("Brouillon prêt");
                    return Ok(());
                }
                let cfg = tab.cfg.clone();
                return self.open(cfg, None);
            }
            "/close" => {
                self.can_close(i)?;
                if self.tabs.len() == 1 {
                    return Err("Dernier onglet · Ctrl+Q pour quitter".into());
                }
                self.remove_tab(i, false);
                self.load_recent();
            }
            "/tabs" if !args.is_empty() => {
                let n = args
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=self.tabs.len()).contains(n))
                    .ok_or("Onglet introuvable")?;
                self.focus(n - 1);
            }
            "/resume" => {
                let cfg = tab.cfg.clone();
                let id = crate::commands::session_id(&cfg, args)?;
                return self.open(cfg, Some(id));
            }
            "/project" if op == "browse" => {
                let path = root.join(rest);
                return self.browse(path);
            }
            "/project" if matches!(op, "open" | "cd") => {
                let mut cfg = tab.cfg.clone();
                let path = if op == "cd" {
                    if rest.is_empty() {
                        return Err("/project cd dossier".into());
                    }
                    root.join(rest).canonicalize().map_err(|e| e.to_string())?
                } else {
                    self.workspace
                        .projects
                        .get(rest)
                        .ok_or("Projet introuvable")?
                        .clone()
                };
                if !path.is_dir() {
                    return Err("Dossier du projet absent".into());
                }
                if let Some(index) = self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.cfg.cwd == path && t.bot.is_none() && t.parent.is_none())
                    .max_by_key(|(_, t)| t.last_active)
                    .map(|(idx, _)| idx)
                {
                    self.focus(index);
                } else {
                    cfg.session_dir = std::env::var_os("HARNESS_SESSION_DIR")
                        .filter(|p| !p.is_empty())
                        .map_or_else(|| path.join(".harness/sessions"), PathBuf::from);
                    cfg.cwd = path;
                    return self.open(cfg, None);
                }
            }
            "/artifact" if op == "show" || op == "use" => {
                let text = self
                    .workspace
                    .artifact(root, key)
                    .ok_or("Artefact introuvable")?;
                if op == "show" {
                    tab.app.push_line(&format!("\n◇ {key}\n{text}\n"));
                } else {
                    if tab.app.busy {
                        return Err("Session occupée".into());
                    }
                    let prompt = format!("Contexte ({key}) :\n{text}\n\n{value}");
                    tab.prompt(prompt.clone());
                    self.fire(i, "submit", &prompt);
                }
            }
            "/artifact" if op == "save" => {
                if key.is_empty() || !value.is_empty() {
                    return Err("/artifact save [global:]nom".into());
                }
                if tab.last.is_empty() {
                    return Err("Aucune réponse à enregistrer".into());
                }
                let text = tab.last.clone();
                self.edit(i, cmd, &format!("set {key} {text}"))?;
                self.fire(
                    i,
                    &format!("artifact:{}", key.trim_start_matches("global:")),
                    &text,
                );
            }
            "/providers" => {
                let id = ProviderId::parse(op).ok_or("Provider inconnu · F10")?;
                let mut cfg = tab.cfg.clone();
                if id != cfg.provider.id {
                    cfg.provider = AppConfig::profile(id);
                }
                if !rest.is_empty() {
                    cfg.provider.model = Some(rest.into());
                }
                cfg.validate_budget()?;
                if !matches!(id, ProviderId::Mock | ProviderId::Ollama)
                    && cfg.provider.api_key.is_none()
                {
                    self.connection = Some((cfg, String::new()));
                } else {
                    self.discover(&cfg);
                    return self.open(cfg, None);
                }
            }
            // Sans argument, la branche PAGE_COMMANDS ouvre la liste navigable ;
            // ici il ne reste que le choix direct d'un modele.
            "/model" => {
                let mut cfg = tab.cfg.clone();
                cfg.provider.model = Some(args.to_string());
                cfg.validate_budget()?;
                return self.open(cfg, None);
            }
            "/settings" => {
                let mut cfg = tab.cfg.clone();
                let n = rest
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("Nombre positif attendu")?;
                match op {
                    "steps" => cfg.max_steps = n,
                    "budget" => cfg.context_budget = n as u64,
                    "output" => cfg.max_output_chars = n,
                    _ => return Err("/settings steps|budget|output nombre".into()),
                }
                cfg.validate_budget()?;
                return self.open(cfg, None);
            }
            "/subagent" => {
                let (mode, mission) = subagent_args(args, tab.cfg.mode);
                if mission.is_empty() {
                    return Err("/subagent [read-only|default|accept|auto|inherit] mission".into());
                }
                self.delegate(i, mission, mode, None)?
            }
            "/skill" if op == "run" => {
                if tab.app.busy {
                    return Err("Session occupée".into());
                }
                let text = self
                    .workspace
                    .local
                    .get(root)
                    .and_then(|p| p.skills.get(key))
                    .ok_or("Skill introuvable")?;
                let prompt = skill_prompt(text, value);
                tab.prompt(prompt.clone());
                self.fire(i, "submit", &prompt);
            }
            "/workflow" if op == "run" => self.run(i, key, value)?,
            "/bot" if op == "run" => self.active = self.launch(i, key, value)?,
            "/emit" => {
                let event = format!("action:{op}");
                check_event(&event)?;
                tab.app.set_notice(format!("Action · {op}"));
                self.fire(i, &event, rest);
            }
            "/project" | "/workflow" | "/artifact" | "/bot" | "/hook" | "/skill" => {
                self.edit(i, cmd, args)?;
                if cmd == "/artifact" && op == "set" {
                    self.fire(
                        i,
                        &format!("artifact:{}", key.trim_start_matches("global:")),
                        value,
                    );
                }
            }
            _ if tab.app.busy => return Err("Tour en cours · Ctrl+N pour une autre session".into()),
            "/mode" if (tab.bot.is_some() || tab.parent.is_some()) && !args.is_empty() => {
                return Err("Bots et sous-agents en lecture seule".into());
            }
            _ if cmd.starts_with('/') => {
                if cmd == "/mode"
                    && let Some(mode) = harness::PermissionMode::parse(args)
                {
                    tab.cfg.mode = mode;
                }
                tab.engine.send(line);
            }
            _ => {
                tab.prompt(line.to_string());
                self.fire(i, "submit", line);
            }
        }
        Ok(())
    }

    fn delegate(
        &mut self,
        parent: usize,
        task: &str,
        mode: PermissionMode,
        reply: Option<Sender<ToolResult>>,
    ) -> Result<(), String> {
        let source = &self.tabs[parent];
        if source.bot.is_some() || source.parent.is_some() {
            return Err("Délégation réservée à la session principale".into());
        }
        if self.tabs.len() >= 32 {
            return Err("Limite de 32 onglets".into());
        }
        let mut cfg = source.cfg.clone();
        // Le mode est fixé au lancement : le sous-agent ne l'élargira pas
        // lui-même en cours de route.
        cfg.mode = mode;
        cfg.session = None;
        let mut child = Tab::start(cfg, false);
        child.parent = Some(parent);
        child.reply = reply;
        child.title = format!("↳ {}", short(task, 24));
        self.tabs[parent]
            .app
            .push_line(&format!("\n  {} · F12\n", child.title));
        child.prompt(task.into());
        self.tabs.push(child);
        self.refresh_menu(&[11, 12]);
        Ok(())
    }

    /// Reponse de l'utilisateur a la banniere y/n : elle concerne soit une
    /// escalade de sous-agent, soit une approbation d'outil.
    fn approve(&mut self, accepted: bool) {
        if let Some((task, mode, reply)) = self.tabs[self.active].delegation.take() {
            if accepted {
                if let Err(e) = self.delegate(self.active, &task, mode, Some(reply.clone())) {
                    let _ = reply.send(ToolResult::err(e));
                }
            } else {
                let _ = reply.send(ToolResult::err("Délégation refusée par l'utilisateur"));
            }
            let tab = &mut self.tabs[self.active];
            tab.app.pending = None;
            tab.app.set_notice(if accepted {
                format!("Sous-agent autorisé · {}", mode.as_str())
            } else {
                "Sous-agent refusé".into()
            });
            return;
        }
        let tab = &mut self.tabs[self.active];
        if let Some(reply) = tab.approval.take() {
            let _ = reply.send(accepted);
        }
        tab.app.pending = None;
        tab.app.set_notice(if accepted {
            "Outil autorisé"
        } else {
            "Outil refusé"
        });
    }

    /// Reconstruit la rubrique ouverte quand son contenu vient de changer, en
    /// gardant la recherche et la sélection de l'utilisateur.
    fn refresh_menu(&mut self, pages: &[usize]) {
        if !self.menu.as_ref().is_some_and(|m| pages.contains(&m.page)) {
            return;
        }
        let old = self.menu.take().unwrap();
        self.menu(old.page);
        let menu = self.menu.as_mut().unwrap();
        menu.query = old.query;
        menu.selected = old.selected.min(menu.filtered().count().saturating_sub(1));
    }

    fn report(&mut self, i: usize, reason: StopReason) {
        let child = &mut self.tabs[i];
        let Some(parent) = child.parent else { return };
        let result = if reason == StopReason::Completed {
            ToolResult::ok(harness::tools::truncate(
                &child.last,
                child.cfg.max_output_chars,
            ))
        } else {
            ToolResult::err(reason.as_str())
        };
        let title = child.title.clone();
        if let Some(reply) = child.reply.take() {
            let _ = reply.send(result);
        } else {
            self.tabs[parent]
                .app
                .push_line(&format!("\n  {title}\n{}\n", result.content));
        }
        self.refresh_menu(&[11, 12]);
    }

    fn run(&mut self, index: usize, name: &str, input: &str) -> Result<(), String> {
        let tab = &mut self.tabs[index];
        if tab.app.busy {
            return Err("Session occupée".into());
        }
        let steps = self
            .workspace
            .local
            .get(&tab.cfg.cwd)
            .and_then(|p| p.workflows.get(name))
            .ok_or("Workflow introuvable")?;
        if steps.is_empty() || steps.len() > 16 {
            return Err("Nombre d'étapes invalide".into());
        }
        let mut prompts = VecDeque::new();
        for step in steps {
            let mut expanded = String::new();
            let mut remaining = step.as_str();
            while let Some((text, tail)) = remaining.split_once("{{artifact:") {
                let (key, rest) = tail
                    .split_once("}}")
                    .ok_or("Référence d'artefact incomplète")?;
                let artifact = self
                    .workspace
                    .artifact(&tab.cfg.cwd, key)
                    .ok_or_else(|| format!("Artefact introuvable : {key}"))?;
                expanded.push_str(text);
                expanded.push_str(artifact);
                remaining = rest;
            }
            expanded.push_str(remaining);
            prompts.push_back(expanded.replace("{{input}}", input));
        }
        if let Some(bot) = &tab.bot {
            let project = &self.workspace.local[&tab.cfg.cwd];
            if let Some(skill) = project.bots.get(bot).and_then(|b| b.skill.as_ref()) {
                let text = project
                    .skills
                    .get(skill)
                    .ok_or("Skill du bot introuvable")?;
                for prompt in &mut prompts {
                    *prompt = skill_prompt(text, prompt);
                }
            }
        }
        tab.total = prompts.len();
        tab.app.anchor = None;
        tab.flow = Some(name.into());
        tab.steps = prompts;
        tab.next_step();
        Ok(())
    }

    fn launch(&mut self, source: usize, name: &str, input: &str) -> Result<usize, String> {
        let mut cfg = self.tabs[source].cfg.clone();
        let bot = self
            .workspace
            .local
            .get(&cfg.cwd)
            .and_then(|p| p.bots.get(name))
            .ok_or("Bot introuvable")?;
        let flow = bot.workflow.clone();
        let previous = self
            .tabs
            .iter()
            .position(|t| t.cfg.cwd == cfg.cwd && t.bot.as_deref() == Some(name));
        if previous.is_some_and(|i| self.tabs[i].app.busy) {
            return Err(format!("{name} déjà actif"));
        }
        if previous.is_none() && self.tabs.len() >= 32 {
            return Err(format!("Bot {name} : limite de 32 onglets atteinte"));
        }
        // Un bot ne doit pas obtenir les permissions interactives du terminal.
        cfg.mode = harness::PermissionMode::ReadOnly;
        cfg.session = None;
        let mut tab = Tab::start(cfg, false);
        tab.bot = Some(name.into());
        tab.title = format!("Bot · {name}");
        let index = if let Some(i) = previous {
            self.tabs[i] = tab;
            i
        } else {
            self.tabs.push(tab);
            self.tabs.len() - 1
        };
        self.run(index, &flow, input)?;
        Ok(index)
    }

    fn fire(&mut self, index: usize, event: &str, data: &str) {
        if self.tabs[index].parent.is_some() {
            return;
        }
        let root = self.tabs[index].cfg.cwd.clone();
        let Some(project) = self.workspace.local.get(&root) else {
            return;
        };
        let actions: Vec<_> = project
            .hooks
            .values()
            .filter(|h| h.event == event)
            .map(|h| h.action.clone())
            .collect();
        let mut events = vec![event.to_owned()];
        for action in actions {
            match split(&action) {
                ("notify", message) => self.tabs[index]
                    .app
                    .set_notice(message.replace("{{input}}", &short(data, 60))),
                ("save", key) if !data.is_empty() => {
                    if let Err(e) = self.edit(index, "/artifact", &format!("set {key} {data}")) {
                        self.tabs[index].error(&e);
                    }
                }
                ("emit", id) => events.push(format!("action:{id}")),
                _ => {}
            }
        }
        // Les hooks ne se rappellent pas et un bot ne declenche pas d'autre bot.
        if self.tabs[index].bot.is_some() {
            return;
        }
        let bots: Vec<_> = self.workspace.local[&root]
            .bots
            .iter()
            .filter(|(_, b)| {
                b.enabled
                    && events
                        .iter()
                        .any(|e| split(&b.trigger) == ("on", e.as_str()))
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in bots {
            if let Err(e) = self.launch(index, &key, data) {
                self.tabs[index].error(&e);
            }
        }
    }

    fn schedule(&mut self, minute: u64) -> bool {
        if minute <= self.minute {
            return false;
        }
        self.minute = minute;
        let mut seen = BTreeSet::new();
        let mut due = Vec::new();
        for (i, tab) in self.tabs.iter().enumerate() {
            let root = &tab.cfg.cwd;
            if tab.bot.is_some() || tab.parent.is_some() || !seen.insert(root) {
                continue;
            }
            if let Some(project) = self.workspace.local.get(root) {
                for (name, bot) in &project.bots {
                    if bot.enabled
                        && let ("cron", spec) = split(&bot.trigger)
                        && cron_matches(spec, minute) == Ok(true)
                    {
                        due.push((i, name.clone()));
                    }
                }
            }
        }
        for (i, key) in &due {
            let Some(file) = &self.file else { continue };
            match claim_cron(file, &self.tabs[*i].cfg.cwd, key, minute) {
                Ok(Some(lock)) => match self.launch(*i, key, "") {
                    Ok(index) => self.tabs[index].cron = Some(lock),
                    Err(e) => self.tabs[*i].error(&e),
                },
                Ok(None) => {}
                Err(e) => self.tabs[*i].error(&e.to_string()),
            }
        }
        !due.is_empty()
    }

    pub fn drain(&mut self) -> bool {
        let mut dirty = self.schedule(now());
        // Detection des modeles : le thread n'a que des noms a rendre, et une
        // erreur reste une notice, jamais un arret du studio.
        let received = self.discovery.as_ref().map(Receiver::try_recv);
        match received {
            Some(Ok((id, Ok(models)))) if !models.is_empty() => {
                self.discovery = None;
                let count = models.len();
                self.store_models(id, models);
                self.refresh_menu(&[15]);
                self.tabs[self.active]
                    .app
                    .set_notice(format!("{count} modèle(s) détecté(s) · /model"));
                dirty = true;
            }
            Some(Ok((_, Ok(_)))) => {
                self.discovery = None;
                self.tabs[self.active]
                    .app
                    .set_notice("Aucun modèle annoncé par le provider");
                dirty = true;
            }
            Some(Ok((_, Err(error)))) => {
                self.discovery = None;
                self.tabs[self.active]
                    .app
                    .set_notice(format!("Modèles indisponibles : {error}"));
                dirty = true;
            }
            Some(Err(TryRecvError::Disconnected)) => self.discovery = None,
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        for i in 0..self.tabs.len() {
            let mut text = String::new();
            for _ in 0..512 {
                let tab = &mut self.tabs[i];
                if tab.stopped {
                    break;
                }
                let message = match tab.engine.receive() {
                    Ok(message) => message,
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => Out::Exit,
                };
                dirty = true;
                if let Out::Text(delta) = message {
                    text.push_str(&delta);
                    continue;
                }
                if !text.is_empty() {
                    tab.app.push_markdown(&text);
                    text.clear();
                }
                match message {
                    Out::Delegate(task, mode, reply) => {
                        let tab = &mut self.tabs[i];
                        if mode == PermissionMode::ReadOnly {
                            if let Err(e) = self.delegate(i, &task, mode, Some(reply.clone())) {
                                let _ = reply.send(ToolResult::err(e));
                            }
                        } else if tab.app.pending.is_some() {
                            let _ =
                                reply.send(ToolResult::err("Une approbation est déjà en attente"));
                        } else {
                            // Une escalation demandee par le modele passe par
                            // l'utilisateur, meme en mode auto : le parent ne
                            // s'accorde pas de droits tout seul.
                            tab.app.pending = Some(format!(
                                "Sous-agent {} · permissions {} · autoriser ? y/n",
                                short(&task, 32),
                                mode.as_str()
                            ));
                            tab.delegation = Some((task, mode, reply));
                        }
                    }
                    Out::Text(_) => unreachable!(),
                    Out::Session(id) => tab.cfg.session = Some(id),
                    Out::Previous(text) => tab.last = text,
                    Out::Line(line) => {
                        if tab.title == "Brouillon"
                            && let Some(user) = line.trim().strip_prefix("› ")
                        {
                            tab.title = short(user, 28);
                        }
                        tab.app.push_line(&line);
                    }
                    Out::Clear => {
                        tab.timeline.clear();
                        tab.app.clear_conversation();
                        tab.last.clear();
                        if tab.bot.is_none() && tab.parent.is_none() {
                            tab.title = "Brouillon".into();
                        }
                        self.fire(i, "clear", "");
                    }
                    Out::Note(note) => tab.app.set_notice(note),
                    Out::Busy(true) => {
                        tab.failed = false;
                        tab.app.set_busy(true);
                    }
                    Out::Busy(false) => {}
                    Out::Status(status) => tab.app.status = status,
                    Out::Diff(diff) => tab.app.push_diff(&diff),
                    Out::Read(title, body) => tab.app.transcript.push_read(title, &body),
                    Out::Approve { question, reply } => {
                        tab.app.pending = Some(question);
                        tab.approval = Some(reply);
                    }
                    Out::Tool(name, preview) => self.fire(i, &format!("tool:{name}"), &preview),
                    Out::Finished(reason, answer) => {
                        if tab.flow.is_some()
                            && let Some(step) = tab.timeline.last_mut()
                        {
                            step.mark = if reason == StopReason::Completed {
                                '✓'
                            } else {
                                '×'
                            };
                        }
                        tab.failed = reason != StopReason::Completed;
                        tab.last.clone_from(&answer);
                        if reason == StopReason::Completed && !tab.steps.is_empty() {
                            tab.next_step();
                        } else {
                            tab.app.set_busy(false);
                            tab.cron = None;
                            tab.steps.clear();
                            let flow = tab.flow.take();
                            self.report(i, reason);
                            if reason == StopReason::Completed {
                                self.fire(i, "done", &answer);
                                if let Some(flow) = flow {
                                    self.fire(i, &format!("workflow:{flow}"), &answer);
                                }
                            } else if reason != StopReason::Aborted {
                                self.fire(i, "error", reason.as_str());
                            }
                        }
                        if i == self.active && self.menu.as_ref().is_some_and(|m| m.page == 12) {
                            self.refresh_menu(&[11, 12]);
                        }
                    }
                    Out::Exit => {
                        if tab.flow.take().is_some()
                            && let Some(step) = tab.timeline.last_mut()
                        {
                            step.mark = '×';
                        }
                        tab.stopped = true;
                        tab.cron = None;
                        tab.approval = None;
                        tab.app.pending = None;
                        tab.app.set_busy(false);
                        tab.failed = true;
                        tab.error("Moteur arrêté");
                        self.report(i, StopReason::Aborted);
                    }
                }
            }
            let app = &mut self.tabs[i].app;
            if !text.is_empty() {
                app.push_markdown(&text);
            }
            dirty |= app.tick();
        }
        dirty
    }

    pub fn key(&mut self, key: KeyEvent) {
        use KeyCode::*;
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        // AltGr est signalé comme Ctrl+Alt par certains terminaux Windows.
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL) && !alt;
        if let Some((_, secret)) = &mut self.connection {
            match key.code {
                Esc => self.connection = None,
                Char('q') if ctrl => self.quit = true,
                Char(c) if !ctrl && !c.is_whitespace() => secret.push(c),
                Backspace => {
                    secret.pop();
                }
                Enter if !secret.is_empty() => {
                    let (mut cfg, key) = self.connection.take().unwrap();
                    cfg.provider.api_key = Some(key);
                    self.discover(&cfg);
                    match self.open(cfg, None) {
                        Ok(()) => self.tabs[self.active]
                            .app
                            .set_notice("Détection des modèles…"),
                        Err(e) => self.tabs[self.active].error(&e),
                    }
                }
                _ => {}
            }
            return;
        }
        match key.code {
            Char('q') if ctrl => self.quit = true,
            Char('b') if ctrl => self.submit("/sidebar"),
            Up | Down if alt => {
                self.menu = None;
                let tab = &self.tabs[self.active];
                let current = tab
                    .timeline
                    .iter()
                    .position(|s| Some(s.raw) == tab.app.anchor)
                    .unwrap_or(tab.timeline.len());
                let next = if key.code == Up {
                    current.saturating_sub(1)
                } else {
                    current + 1
                };
                self.submit(&format!(
                    "/steps {}",
                    if next < tab.timeline.len() {
                        next + 1
                    } else {
                        0
                    }
                ));
            }
            Char('k') if ctrl => {
                if self.menu.is_some() {
                    self.menu = None;
                } else {
                    self.menu(0);
                }
            }
            Char('n') if ctrl => {
                self.menu = None;
                self.submit("/new");
            }
            Char('w') if alt => {
                self.menu = None;
                self.submit("/close");
            }
            Left | Right if alt => {
                self.menu = None;
                let tabs = self.project_tabs();
                let n = tabs.len();
                let pos = tabs.iter().position(|idx| *idx == self.active).unwrap();
                self.focus(tabs[(pos + if key.code == Left { n - 1 } else { 1 }) % n]);
            }
            F(n @ 1..=12) => self.menu(usize::from(n - 1)),
            BackTab | Tab
                if self.menu.is_none()
                    && (key.code == BackTab || key.modifiers.contains(KeyModifiers::SHIFT)) =>
            {
                let tab = &mut self.tabs[self.active];
                if tab.app.busy || tab.bot.is_some() || tab.parent.is_some() {
                    tab.app
                        .set_notice("Mode verrouillé pendant le tour ou pour un sous-agent");
                    return;
                }
                let modes = PermissionMode::all();
                let index = modes.iter().position(|m| *m == tab.cfg.mode).unwrap();
                self.submit(&format!(
                    "/mode {}",
                    modes[(index + 1) % modes.len()].as_str()
                ));
            }
            Char(action @ ('e' | 'd' | 'u' | 'a')) if ctrl && self.menu.is_some() => {
                self.menu_action(action)
            }
            _ if self.menu.is_some() => {
                let menu = self.menu.as_mut().unwrap();
                let page = menu.page;
                match key.code {
                    Esc => self.menu = None,
                    Enter => self.choose(),
                    Tab | Right => self.menu((page + 1) % PAGES.len()),
                    BackTab | Left => self.menu((page + PAGES.len() - 1) % PAGES.len()),
                    Up => menu.selected = menu.selected.saturating_sub(1),
                    Down => {
                        menu.selected =
                            (menu.selected + 1).min(menu.filtered().count().saturating_sub(1))
                    }
                    Backspace => {
                        menu.query.pop();
                        menu.selected = 0;
                    }
                    Char(c) if !ctrl => {
                        menu.query.push(c);
                        menu.selected = 0;
                    }
                    _ => {}
                }
            }
            _ => {
                let tab = &mut self.tabs[self.active];
                if key.code == Enter
                    && tab.app.busy
                    && tab.app.pending.is_none()
                    && tab.app.palette.is_none()
                    && tab.app.input.first() != Some(&'/')
                {
                    tab.app.set_notice(
                        "Tour en cours · brouillon conservé · Ctrl+N pour une autre session",
                    );
                    return;
                }
                match tab.app.on_key(key, tab.app.viewport.max(1)) {
                    Action::Quit => self.quit = true,
                    Action::Interrupt => {
                        if let Some((_, _, reply)) = tab.delegation.take() {
                            let _ = reply.send(ToolResult::err("Délégation interrompue"));
                            tab.app.pending = None;
                        }
                        tab.steps.clear();
                        tab.engine.abort();
                        tab.app.set_notice("Interruption demandée");
                        for child in &self.tabs {
                            if child.parent == Some(self.active) && child.reply.is_some() {
                                child.engine.abort();
                            }
                        }
                    }
                    Action::Approve(accepted) => self.approve(accepted),
                    Action::Submit(line) => self.submit(&line),
                    Action::Copy(text) => crate::clipboard::copy(&text),
                    Action::None => {}
                }
            }
        }
    }

    pub fn mouse(&mut self, mut mouse: MouseEvent) {
        if self.connection.is_some() {
            return;
        }
        let point = (mouse.column, mouse.row).into();
        if self.menu.is_none()
            && self.tree.contains(point)
            && matches!(
                mouse.kind,
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            )
        {
            let offset = self.tree_offset.unwrap_or_default();
            self.tree_offset = Some(if mouse.kind == MouseEventKind::ScrollUp {
                offset.saturating_sub(1)
            } else {
                (offset + 1).min(self.tree_max)
            });
            return;
        }
        if mouse.kind == MouseEventKind::Moved {
            if let Some(menu) = &mut self.menu
                && let Some((_, cmd)) = self.hits.iter().find(|(r, _)| r.contains(point))
                && let Some(n) = cmd.strip_prefix('#')
            {
                menu.selected = n.parse().unwrap_or_default();
            }
            return;
        }
        if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
            if let Some((_, cmd)) = self
                .hits
                .iter()
                .rev()
                .find(|(area, _)| area.contains(point))
            {
                let cmd = cmd.clone();
                if let Some(action) = cmd.strip_prefix("action:")
                    && let Some((key, n)) = action.split_once(':')
                {
                    if let Some(menu) = &mut self.menu {
                        menu.selected = n.parse().unwrap_or_default();
                    }
                    self.menu_action(if key == "archive" { 'a' } else { 'd' });
                } else if let Some(n) = cmd.strip_prefix('!') {
                    let app = &mut self.tabs[self.active].app;
                    if let Some(p) = app.palette.as_mut() {
                        p.selected = n.parse().unwrap_or_default();
                        app.accept_completion();
                    }
                } else if let Some(n) = cmd.strip_prefix('#') {
                    if let Some(menu) = &mut self.menu {
                        menu.selected = n.parse().unwrap_or_default();
                    }
                    self.choose();
                } else {
                    self.menu = None;
                    self.submit(&cmd);
                }
                return;
            }
            if self.menu.take().is_some() {
                return;
            }
        }
        if let Some(menu) = &mut self.menu {
            match mouse.kind {
                MouseEventKind::ScrollUp => menu.selected = menu.selected.saturating_sub(1),
                MouseEventKind::ScrollDown => {
                    menu.selected =
                        (menu.selected + 1).min(menu.filtered().count().saturating_sub(1))
                }
                _ => {}
            }
            return;
        }
        if !self.chat.contains(point)
            && !matches!(mouse.kind, MouseEventKind::Drag(_) | MouseEventKind::Up(_))
        {
            return;
        }
        mouse.row = mouse.row.saturating_sub(self.chat.y);
        mouse.column = mouse.column.saturating_sub(self.chat.x);
        let app = &mut self.tabs[self.active].app;
        if let Action::Copy(text) = app.on_mouse(mouse) {
            crate::clipboard::copy(&text);
            app.set_notice(format!("Copié · {} caractères", text.chars().count()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_core::providers::{ProviderConfig, ProviderId};
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::{Duration, Instant};

    fn setup(tag: &str) -> Studio {
        let root = std::env::temp_dir().join(format!("studio-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let cfg = AppConfig {
            provider: ProviderConfig {
                id: ProviderId::Mock,
                ..Default::default()
            },
            cwd: root.clone(),
            session_dir: root.join("sessions"),
            session: None,
            persist: true,
            max_steps: 4,
            mode: harness::PermissionMode::Default,
            max_output_tokens: None,
            temperature: None,
            max_output_chars: 2000,
            context_budget: 30000,
            reserve_output: 4000,
        };
        Studio::from_tab(
            Tab::new(cfg),
            Some(root.join("workspace.json")),
            Workspace::default(),
        )
    }

    fn finish(studio: &mut Studio) {
        let start = Instant::now();
        loop {
            studio.drain();
            if studio.tabs.iter().all(|t| !t.app.busy) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "moteur bloqué");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn model_receives_child_result_over_sse() {
        use serde_json::json;
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", server.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            for n in 0..3 {
                let (mut socket, _) = server.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(&socket);
                let mut size = 0;
                for line in reader.by_ref().lines() {
                    let line = line.unwrap().to_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(len) = line.strip_prefix("content-length: ") {
                        size = len.parse().unwrap();
                    }
                }
                let mut bytes = vec![0; size];
                reader.read_exact(&mut bytes).unwrap();
                let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                let tools = body["tools"].as_array().unwrap();
                assert_eq!(
                    tools.iter().any(|t| t["function"]["name"] == "subagent"),
                    n != 1
                );
                let delta = match n {
                    0 => {
                        json!({"tool_calls":[{"id":"delegation","index":0,"function":{"name":"subagent","arguments":"{\"task\":\"inspecter\"}"}}]})
                    }
                    1 => json!({"content":"rapport enfant"}),
                    _ => {
                        let last = body["messages"].as_array().unwrap().last().unwrap();
                        assert_eq!(last["content"], "rapport enfant");
                        assert_eq!(last["tool_call_id"], "delegation");
                        json!({"content":"synthèse"})
                    }
                };
                let reason = if n == 0 { "tool_calls" } else { "stop" };
                let chunk = json!({"choices":[{"delta":delta,"finish_reason":reason}]});
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {chunk}\n\ndata: [DONE]\n\n").unwrap();
            }
        });
        let mut s = setup("delegate");
        let root = s.tabs[0].cfg.cwd.clone();
        let mut cfg = s.tabs[0].cfg.clone();
        cfg.provider.id = ProviderId::Anthropic;
        cfg.provider.base_url = Some(url);
        s.open(cfg, None).unwrap();
        s.dispatch("mission").unwrap();
        finish(&mut s);
        assert_eq!(s.tabs[1].last, "synthèse");
        worker.join().unwrap();
        assert_eq!(s.tabs[2].parent, Some(1));
        s.dispatch("/tabs 1").unwrap();
        s.dispatch("/close").unwrap();
        assert_eq!(s.tabs[1].parent, Some(0));
        s.dispatch("/tabs 2").unwrap();
        s.key(KeyEvent::from(KeyCode::BackTab));
        assert_eq!(s.tabs[1].cfg.mode, PermissionMode::ReadOnly);
        assert!(s.dispatch("/mode auto").is_err());
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn subagent_args_never_steal_a_mission_word() {
        let parent = PermissionMode::Auto;
        assert_eq!(
            subagent_args("plan de test", parent),
            (PermissionMode::ReadOnly, "plan de test")
        );
        assert_eq!(
            subagent_args("accept corriger les tests", parent),
            (PermissionMode::Accept, "corriger les tests")
        );
        assert_eq!(
            subagent_args("inherit suite de la mission", parent),
            (PermissionMode::Auto, "suite de la mission")
        );
        assert_eq!(
            subagent_args("  Mission sans mode  ", parent),
            (PermissionMode::ReadOnly, "Mission sans mode")
        );
    }

    /// Le modele ne peut pas s'accorder des droits tout seul : hors lecture
    /// seule, le sous-agent n'est lance qu'apres un y explicite.
    #[test]
    fn escalated_delegation_waits_for_the_user() {
        let mut s = setup("delegate-mode");
        let root = s.tabs[0].cfg.cwd.clone();
        let (reply, answer) = std::sync::mpsc::channel();
        s.tabs[0].delegation = Some(("mission".into(), PermissionMode::Accept, reply));
        s.tabs[0].app.pending = Some("Sous-agent · autoriser ?".into());
        s.approve(false);
        assert!(
            answer.recv().unwrap().is_error,
            "un refus revient au modele"
        );
        assert_eq!(s.tabs.len(), 1, "aucun onglet cree sans accord");
        let (reply, answer) = std::sync::mpsc::channel();
        s.tabs[0].delegation = Some(("mission".into(), PermissionMode::Accept, reply));
        s.tabs[0].app.pending = Some("Sous-agent · autoriser ?".into());
        s.approve(true);
        assert_eq!(s.tabs.len(), 2);
        assert_eq!(s.tabs[1].cfg.mode, PermissionMode::Accept);
        assert_eq!(s.tabs[1].parent, Some(0));
        finish(&mut s);
        let result = answer.recv().unwrap();
        assert!(!result.is_error, "{}", result.content);
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn subagent_command_spawns_with_the_typed_mode() {
        let mut s = setup("delegate-cmd");
        let root = s.tabs[0].cfg.cwd.clone();
        s.dispatch("/subagent accept Vérifie les tests").unwrap();
        assert_eq!(s.tabs[1].cfg.mode, PermissionMode::Accept);
        assert_eq!(s.tabs[1].parent, Some(0));
        finish(&mut s);
        s.dispatch("/subagent").unwrap();
        assert_eq!(
            s.menu.as_ref().unwrap().page,
            11,
            "sans argument, /subagent ouvre F12"
        );
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn settings_and_secret_entry_are_isolated() {
        let mut s = setup("settings");
        let root = s.tabs[0].cfg.cwd.clone();
        s.key(KeyEvent::from(KeyCode::BackTab));
        assert_eq!(s.tabs[0].cfg.mode, PermissionMode::Accept);
        assert!(s.dispatch("/settings budget 300").is_err());
        s.dispatch("/settings steps 8").unwrap();
        assert_eq!(s.tabs[1].cfg.max_steps, 8);
        assert_eq!(s.tabs[0].cfg.max_steps, 4);
        s.tabs[1].cfg.provider.id = ProviderId::Mistral;
        // Detection des modeles : un port ferme echoue tout de suite, sans
        // toucher au vrai service pendant les tests.
        s.tabs[1].cfg.provider.base_url = Some("http://127.0.0.1:1/v1".into());
        s.dispatch("/providers mistral test").unwrap();
        for c in "test-secret".chars() {
            s.key(KeyEvent::from(KeyCode::Char(c)));
        }
        let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
        terminal.draw(|f| crate::ui::studio(f, &mut s)).unwrap();
        assert!(!format!("{:?}", terminal.backend().buffer()).contains("test-secret"));
        s.key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(
            s.tabs[2].cfg.provider.api_key.as_deref(),
            Some("test-secret")
        );
        assert!(s.tabs[1].app.input.is_empty() && s.tabs[1].app.history.is_empty());
        finish(&mut s);
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn model_lists_and_switches_in_a_new_tab() {
        let mut s = setup("model");
        let root = s.tabs[0].cfg.cwd.clone();
        s.store_models(ProviderId::Mock, vec!["mock-1".into(), "mock-2".into()]);
        s.dispatch("/model").unwrap();
        let menu = s.menu.as_ref().expect("liste des modeles");
        assert_eq!(menu.page, 15);
        let labels: Vec<&str> = menu.filtered().map(|e| e.label.as_str()).collect();
        assert!(labels.iter().any(|l| l.contains("mock-1")), "{labels:?}");
        assert!(labels.iter().any(|l| l.contains("mock-2")), "{labels:?}");
        s.menu.as_mut().unwrap().selected = 1;
        s.choose();
        assert_eq!(s.tabs[1].cfg.model(), "mock-2");
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn une_detection_en_tache_de_fond_remplit_le_cache() {
        let mut s = setup("detect");
        let root = s.tabs[0].cfg.cwd.clone();
        s.dispatch("/model").unwrap();
        assert_eq!(s.menu.as_ref().unwrap().page, 15);
        let start = Instant::now();
        while known_models(&s.models, ProviderId::Mock).is_empty() {
            s.drain();
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "detection bloquee"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            known_models(&s.models, ProviderId::Mock)
                .first()
                .map(String::as_str),
            Some("mock-1")
        );
        // La rubrique ouverte se remplit toute seule, sans la refermer.
        assert!(
            s.menu
                .as_ref()
                .unwrap()
                .entries
                .iter()
                .any(|e| e.command == "/model mock-1")
        );
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn hook_action_runs_isolated_bot_and_cron_only_once_per_project() {
        let mut s = setup("bots");
        let root = s.tabs[0].cfg.cwd.clone();
        for line in [
            "/artifact set global:guide bref",
            "/workflow set revue Lis {{input}} / {{artifact:global:guide}}",
            "/hook set suivi done emit livraison",
            "/bot set relire revue on action:livraison",
            "/skill set bref En bref : {{input}}",
            "/bot skill relire bref",
            "/bot set matin revue cron * * * * *",
            "Bonjour",
        ] {
            s.dispatch(line).unwrap();
        }
        finish(&mut s);
        assert_eq!(s.tabs.len(), 2);
        assert_eq!(s.active, 0);
        assert_eq!(s.tabs[1].cfg.mode, harness::PermissionMode::ReadOnly);
        assert!(
            s.tabs[1]
                .app
                .transcript
                .lines()
                .join("\n")
                .contains("En bref : Lis (mock) provider pret. / bref")
        );
        assert!(s.dispatch("/skill rm bref").is_err());
        s.dispatch("/bot skill relire -").unwrap();
        s.dispatch("/skill rm bref").unwrap();
        let id = s.tabs[0].cfg.session.clone().unwrap();
        s.dispatch("/new").unwrap();
        s.dispatch(&format!("/resume {id}")).unwrap();
        assert_eq!(s.active, 0);
        assert!(s.schedule(s.minute + 1));
        assert!(!s.schedule(s.minute));
        finish(&mut s);
        assert_eq!(s.tabs.len(), 4);
        assert_eq!(SessionStore::list(&root.join("sessions")).len(), 3);
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workflow_keeps_context_and_stops_on_missing_inputs() {
        let mut s = setup("steps");
        let root = s.tabs[0].cfg.cwd.clone();
        s.dispatch("/workflow set a Analyse {{input}} |> Résume {{last}}")
            .unwrap();
        s.dispatch("/workflow run a test").unwrap();
        finish(&mut s);
        let view = s.tabs[0].app.transcript.lines().join("\n");
        assert!(view.contains("Analyse test") && view.contains("Résume (mock) provider pret."));
        s.dispatch("/workflow set b Essai |> {{artifact:absent}}")
            .unwrap();
        assert!(s.dispatch("/workflow run b").is_err());
        assert!(!s.tabs[0].app.busy);
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn project_picker_scopes_history_tabs_and_drafts() {
        let mut s = setup("roots");
        let root = s.tabs[0].cfg.cwd.clone();
        let other = root.join("other project");
        std::fs::create_dir(&other).unwrap();
        s.dispatch("projet initial").unwrap();
        finish(&mut s);
        let id = s.tabs[0].cfg.session.clone().unwrap();
        s.tabs[0].app.paste("brouillon");
        s.dispatch("/project browse .").unwrap();
        let menu = s.menu.as_mut().unwrap();
        menu.query = "other project".into();
        s.choose();
        assert_eq!(s.tabs.len(), 1);
        s.choose();
        finish(&mut s);
        assert_eq!(s.tabs[s.active].cfg.cwd, other.canonicalize().unwrap());
        assert_eq!(s.project_tabs(), vec![1]);
        s.key(KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
        assert_eq!(s.active, 1);
        s.tabs[1].cfg.session_dir = root.join("sessions");
        s.load_recent();
        assert!(s.recent.is_empty());
        assert!(s.dispatch(&format!("/resume {id}")).is_err());
        s.menu(2);
        assert_eq!(s.menu.take().unwrap().entries.len(), 1);
        s.dispatch("/project cd ..").unwrap();
        assert_eq!(s.active, 0);
        assert_eq!(s.tabs[0].app.input_string(), "brouillon");
        assert_eq!(s.recent[0].0, "projet initial");
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn altgr_completion_and_ctrl_c_do_not_quit_or_send() {
        let mut s = setup("altgr");
        let root = s.tabs[0].cfg.cwd.clone();
        std::fs::write(root.join("demo.rs"), "").unwrap();
        s.key(KeyEvent::new(
            KeyCode::Char('@'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ));
        assert_eq!(s.tabs[0].app.input_string(), "@");
        assert_eq!(
            s.tabs[0].app.palette.as_ref().unwrap().accepted(),
            Some("@demo.rs")
        );
        let clear = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        s.key(clear);
        s.key(clear);
        assert!(!s.quit && s.tabs[0].app.input.is_empty() && s.tabs[0].app.palette.is_none());
        assert_eq!(s.tabs[0].app.cursor, 0);
        s.dispatch("/new").unwrap();
        assert_eq!(s.tabs.len(), 1);
        assert!(!root.join("sessions").exists());
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn themes_preview_cancel_and_persist_without_messages() {
        let mut s = setup("themes");
        let root = s.tabs[0].cfg.cwd.clone();
        s.dispatch("/theme").unwrap();
        let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
        let mut colors = BTreeSet::new();
        for i in 0..10 {
            s.menu.as_mut().unwrap().selected = i;
            terminal.draw(|f| crate::ui::studio(f, &mut s)).unwrap();
            let bg = terminal.backend().buffer()[(119, 5)].bg;
            assert_eq!(bg, THEMES[i].bg);
            colors.insert(format!("{bg:?}"));
        }
        assert_eq!(colors.len(), 10);
        s.key(KeyEvent::from(KeyCode::Esc));
        assert_eq!(s.theme().name, "Menthe");
        s.dispatch("/theme").unwrap();
        s.key(KeyEvent::from(KeyCode::Down));
        s.choose();
        assert_eq!(
            Workspace::load(s.file.as_deref().unwrap()).unwrap().theme,
            "Minuit"
        );
        assert!(!root.join("sessions").exists());
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn archive_restore_and_confirm_deletion_from_history() {
        let mut s = setup("archive");
        let root = s.tabs[0].cfg.cwd.clone();
        let dir = root.join("sessions");
        s.dispatch("Conversation à conserver").unwrap();
        finish(&mut s);
        let id = s.tabs[0].cfg.session.clone().unwrap();
        s.menu(2);
        s.key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert!(s.tabs[0].cfg.session.is_none());
        assert!(SessionStore::list(&dir).is_empty());
        assert_eq!(SessionStore::list(&dir.join("archive"))[0].id, id);
        s.menu(14);
        s.choose();
        assert_eq!(SessionStore::open(&dir, &id).unwrap().messages().len(), 2);
        s.menu_action('d');
        s.choose();
        assert_eq!(SessionStore::list(&dir).len(), 1);
        s.menu_action('d');
        s.key(KeyEvent::from(KeyCode::Down));
        s.choose();
        assert!(SessionStore::list(&dir).is_empty());
        assert!(s.recent.is_empty());
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workflow_navigation_survives_sidebar_and_resize() {
        let mut s = setup("navigation");
        let root = s.tabs[0].cfg.cwd.clone();
        s.dispatch("/workflow set test Inspecte {{input}} |> Résume {{last}}")
            .unwrap();
        s.dispatch(&format!("/workflow run test {}", "détail ".repeat(120)))
            .unwrap();
        finish(&mut s);
        assert_eq!(
            s.tabs[0]
                .timeline
                .iter()
                .map(|step| step.mark)
                .collect::<String>(),
            "✓✓"
        );
        let draw = |s: &mut Studio, w, h| {
            let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
            t.draw(|f| crate::ui::studio(f, s)).unwrap();
        };
        let click = |s: &mut Studio, command: &str| {
            let r = s.hits.iter().find(|(_, cmd)| cmd == command).unwrap().0;
            s.mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: r.x,
                row: r.y,
                modifiers: KeyModifiers::NONE,
            });
        };
        draw(&mut s, 120, 28);
        click(&mut s, "/steps 2");
        let start = |s: &Studio| {
            let a = &s.tabs[0].app;
            a.transcript.lines()[a.view_start()].clone()
        };
        assert!(start(&s).contains("étape 2/2"));
        let width = s.chat.width;
        s.key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL));
        draw(&mut s, 120, 28);
        assert!(s.tree.is_empty() && s.chat.width > width);
        assert!(start(&s).contains("étape 2/2"));
        click(&mut s, "/sidebar");
        draw(&mut s, 80, 22);
        assert!(!s.tree.is_empty());
        assert!(start(&s).contains("étape 2/2"));
        s.key(KeyEvent::new(KeyCode::Up, KeyModifiers::ALT));
        assert!(start(&s).contains("étape 1/2"));
        s.dispatch("/steps 0").unwrap();
        assert!(s.tabs[0].app.anchor.is_none());
        s.dispatch("/subagent Lecture").unwrap();
        finish(&mut s);
        draw(&mut s, 120, 28);
        click(&mut s, "/tabs 2");
        assert_eq!(s.tabs[s.active].parent, Some(0));
        draw(&mut s, 120, 28);
        click(&mut s, "/tabs 1");
        assert_eq!(s.active, 0);
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn studio_handles_click_search_tabs_and_resizing() {
        let mut s = setup("screen");
        let root = s.tabs[0].cfg.cwd.clone();
        let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
        terminal.draw(|f| crate::ui::studio(f, &mut s)).unwrap();
        let target = s.hits.iter().find(|(_, cmd)| cmd == "/artifact").unwrap().0;
        s.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: target.x,
            row: target.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(s.menu.as_ref().unwrap().page, 4);
        for c in "global".chars() {
            s.key(KeyEvent::from(KeyCode::Char(c)));
        }
        for (w, h) in [(120, 32), (60, 14), (12, 6), (1, 1)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|f| crate::ui::studio(f, &mut s)).unwrap();
        }
        s.key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(s.tabs[0].app.input_string(), "/artifact set global:");
        s.key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
        assert_eq!(s.active, 1);
        assert!(s.tabs[1].app.input.is_empty());
        finish(&mut s);
        drop(s);
        std::fs::remove_dir_all(root).unwrap();
    }
}
