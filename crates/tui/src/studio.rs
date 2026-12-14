//! Le studio multiplexe des moteurs independants. Seul le moteur touche l'agent.
use crate::app::{Action, App};
use crate::commands::COMMANDS;
use crate::config::AppConfig;
use crate::engine::{Engine, Out, short};
use harness::workspace::{Workspace, check_event, claim_cron, config_file, cron_matches, split};
use harness::{SessionStore, StopReason};
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{SystemTime, UNIX_EPOCH};

pub const PAGE_COMMANDS: [&str; 8] = [
    "/menu",
    "/tabs",
    "/sessions",
    "/project",
    "/artifact",
    "/workflow",
    "/hook",
    "/bot",
];
pub const PAGES: [&str; 8] = [
    "Commandes",
    "Onglets",
    "Sessions",
    "Projets",
    "Artefacts",
    "Workflows",
    "Hooks",
    "Bots",
];

pub struct Tab {
    pub app: App,
    pub cfg: AppConfig,
    pub title: String,
    pub bot: Option<String>,
    engine: Engine,
    approval: Option<Sender<bool>>,
    last: String,
    flow: Option<String>,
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
        let mut app = App::new(80, 1);
        app.set_root(cfg.cwd.clone());
        app.status = cfg.label();
        Self {
            engine: Engine::spawn(cfg.clone()),
            cfg,
            app,
            title: "Nouvelle session".into(),
            approval: None,
            last: String::new(),
            bot: None,
            flow: None,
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
        if self.title == "Nouvelle session" {
            self.title = short(&text, 28);
        }
        self.app.set_busy(true);
        self.app.scroll = 0;
        self.engine.prompt(text);
    }

    fn next_step(&mut self) {
        if let Some(step) = self.steps.pop_front() {
            self.app.push_line(&format!(
                "\n  ◇ {} · {} restante(s)\n",
                self.flow.as_deref().unwrap_or_default(),
                self.steps.len()
            ));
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

pub struct Studio {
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
        studio.fire(0, "open", "");
        studio
    }

    fn from_tab(tab: Tab, file: Option<PathBuf>, workspace: Workspace) -> Self {
        Self {
            tabs: vec![tab],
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

    fn menu(&mut self, page: usize) {
        let tab = &self.tabs[self.active];
        let root = &tab.cfg.cwd;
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
                add("+ Nouvelle session", "Ctrl+N", "/new".into());
                for (i, t) in self.tabs.iter().enumerate() {
                    add(
                        &t.title,
                        &t.cfg.cwd.display().to_string(),
                        format!("/tabs {}", i + 1),
                    );
                }
            }
            2 => {
                add("+ Nouvelle session", "Ctrl+N", "/new".into());
                if tab.cfg.persist {
                    for session in SessionStore::inspect(&tab.cfg.session_dir) {
                        add(
                            session.first_user.as_deref().unwrap_or("Sans titre"),
                            &format!("{} · {} msg", session.meta.id, session.messages),
                            format!("/resume {}", session.meta.id),
                        );
                    }
                }
            }
            3 => {
                add(
                    "+ Enregistrer un projet",
                    "nom [dossier] · dossier courant par défaut",
                    "/project add ".into(),
                );
                for (key, path) in &self.workspace.projects {
                    add(
                        key,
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
            _ => {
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
                            if b.enabled { "Suspendre" } else { "Activer" },
                            k,
                            format!("/bot {op} {k}"),
                        );
                    }
                }
            }
        }
        self.menu = Some(Menu {
            page,
            entries,
            query: String::new(),
            selected: 0,
        });
    }

    fn choose(&mut self) {
        let Some(menu) = self.menu.take() else { return };
        let Some(entry) = menu.filtered().nth(menu.selected) else {
            return;
        };
        if entry.command.ends_with(' ') {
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
        let (op, rest) = split(args);
        let (key, _) = split(rest);
        if key.is_empty() || !matches!(menu.page, 3..=7) || entry.label.starts_with('+') {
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

    fn open(&mut self, mut cfg: AppConfig, id: Option<String>) -> Result<(), String> {
        if let Some(ref id) = id
            && let Some(i) = self.tabs.iter().position(|tab| {
                tab.cfg.session_dir == cfg.session_dir && tab.cfg.session.as_ref() == Some(id)
            })
        {
            self.active = i;
            return Ok(());
        }
        if self.tabs.len() >= 32 {
            return Err("32 onglets ouverts · /close pour libérer une place".into());
        }
        cfg.session = id;
        self.tabs.push(Tab::new(cfg));
        self.active = self.tabs.len() - 1;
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
            self.menu(page);
            return Ok(());
        }
        match cmd {
            "/exit" | "/quit" => self.quit = true,
            "/new" => {
                let cfg = tab.cfg.clone();
                return self.open(cfg, None);
            }
            "/close" => {
                if tab.app.busy {
                    return Err("Interrompre ce tour avant de fermer".into());
                }
                if self.tabs.len() == 1 {
                    return Err("Dernier onglet · Ctrl+Q pour quitter".into());
                }
                self.tabs.remove(i);
                self.active = i.min(self.tabs.len() - 1);
            }
            "/tabs" if !args.is_empty() => {
                let n = args
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=self.tabs.len()).contains(n))
                    .ok_or("Onglet introuvable")?;
                self.active = n - 1;
            }
            "/resume" => {
                let cfg = tab.cfg.clone();
                let id = crate::commands::session_id(&cfg, args)?;
                return self.open(cfg, Some(id));
            }
            "/project" if op == "open" => {
                let mut cfg = tab.cfg.clone();
                let path = self
                    .workspace
                    .projects
                    .get(rest)
                    .ok_or("Projet introuvable")?;
                if !path.is_dir() {
                    return Err("Dossier du projet absent".into());
                }
                if let Some(index) = self
                    .tabs
                    .iter()
                    .position(|t| t.cfg.cwd == *path && t.bot.is_none())
                {
                    self.active = index;
                } else {
                    cfg.cwd.clone_from(path);
                    cfg.session_dir = path.join(".harness/sessions");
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
            "/workflow" if op == "run" => self.run(i, key, value)?,
            "/bot" if op == "run" => self.active = self.launch(i, key, value)?,
            "/emit" => {
                let event = format!("action:{op}");
                check_event(&event)?;
                tab.app.set_notice(format!("Action · {op}"));
                self.fire(i, &event, rest);
            }
            "/project" | "/workflow" | "/artifact" | "/bot" | "/hook" => {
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
            "/mode" if tab.bot.is_some() && !args.is_empty() => {
                return Err("Bots en lecture seule".into());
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
        let mut tab = Tab::new(cfg);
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
            if tab.bot.is_some() || !seen.insert(root) {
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
                    tab.app.push_line(&text);
                    text.clear();
                }
                match message {
                    Out::Text(_) => unreachable!(),
                    Out::Session(id) => tab.cfg.session = Some(id),
                    Out::Previous(text) => tab.last = text,
                    Out::Line(line) => {
                        if tab.title == "Nouvelle session"
                            && let Some(user) = line.trim().strip_prefix("› ")
                        {
                            tab.title = short(user, 28);
                        }
                        tab.app.push_line(&line);
                    }
                    Out::Clear => {
                        tab.app.clear_conversation();
                        tab.last.clear();
                        if tab.bot.is_none() {
                            tab.title = "Nouvelle session".into();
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
                    Out::Approve { question, reply } => {
                        tab.app.pending = Some(question);
                        tab.approval = Some(reply);
                    }
                    Out::Tool(name, preview) => self.fire(i, &format!("tool:{name}"), &preview),
                    Out::Finished(reason, answer) => {
                        tab.failed = reason != StopReason::Completed;
                        tab.last.clone_from(&answer);
                        if reason == StopReason::Completed && !tab.steps.is_empty() {
                            tab.next_step();
                        } else {
                            tab.app.set_busy(false);
                            tab.cron = None;
                            tab.steps.clear();
                            let flow = tab.flow.take();
                            if reason == StopReason::Completed {
                                self.fire(i, "done", &answer);
                                if let Some(flow) = flow {
                                    self.fire(i, &format!("workflow:{flow}"), &answer);
                                }
                            } else if reason != StopReason::Aborted {
                                self.fire(i, "error", reason.as_str());
                            }
                        }
                    }
                    Out::Exit => {
                        tab.stopped = true;
                        tab.cron = None;
                        tab.approval = None;
                        tab.app.pending = None;
                        tab.app.set_busy(false);
                        tab.failed = true;
                        tab.error("Moteur arrêté");
                    }
                }
            }
            let app = &mut self.tabs[i].app;
            if !text.is_empty() {
                app.push_line(&text);
            }
            dirty |= app.tick();
        }
        dirty
    }

    pub fn key(&mut self, key: KeyEvent) {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            Char('q') if ctrl => self.quit = true,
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
                let n = self.tabs.len();
                self.active = (self.active + if key.code == Left { n - 1 } else { 1 }) % n;
            }
            F(n @ 1..=8) => self.menu(usize::from(n - 1)),
            Char(action @ ('e' | 'd' | 'u')) if ctrl && self.menu.is_some() => {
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
                        tab.steps.clear();
                        tab.engine.abort();
                        tab.app.set_notice("Interruption demandée");
                    }
                    Action::Approve(accepted) => {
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
                    Action::Submit(line) => self.submit(&line),
                    Action::Copy(text) => crate::clipboard::copy(&text),
                    Action::None => {}
                }
            }
        }
    }

    pub fn mouse(&mut self, mut mouse: MouseEvent) {
        let point = (mouse.column, mouse.row).into();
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
                if let Some(n) = cmd.strip_prefix('!') {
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
            if studio
                .tabs
                .iter()
                .all(|t| !t.app.busy && t.cfg.session.is_some())
            {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "moteur bloqué");
            std::thread::sleep(Duration::from_millis(5));
        }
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
                .contains("Lis (mock) provider pret. / bref")
        );
        let id = s.tabs[0].cfg.session.clone().unwrap();
        s.dispatch("/new").unwrap();
        s.dispatch(&format!("/resume {id}")).unwrap();
        assert_eq!(s.active, 0);
        assert!(s.schedule(s.minute + 1));
        assert!(!s.schedule(s.minute));
        finish(&mut s);
        assert_eq!(s.tabs.len(), 4);
        assert_eq!(SessionStore::list(&root.join("sessions")).len(), 4);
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
