# harness-lab

[![CI](https://github.com/CLVwp/harness-lab/actions/workflows/ci.yml/badge.svg)](https://github.com/CLVwp/harness-lab/actions/workflows/ci.yml)
[![Licence Apache 2.0](https://img.shields.io/badge/licence-Apache%202.0-blue)](LICENSE)

**Un studio d’agents de code dans le terminal, écrit en Rust.** Ouvrez plusieurs
projets, déléguez une analyse pendant que vous travaillez et transformez une
revue récurrente en bot. Chaque session a son modèle, son historique et ses
permissions.

[Démarrage](#démarrage) · [Providers](#providers) · [Studio](#studio) ·
[Skills et sous-agents](#skills-et-sous-agents) · [Automatisation](#workflows-hooks-et-bots) · [Architecture](#les-couches)

## Démarrage

Avec [Rust stable](https://rustup.rs/) et Git :

```bash
git clone https://github.com/CLVwp/harness-lab.git
cd harness-lab
cargo run --locked -- --provider mock
```

Le mode `mock` donne une réponse fixe, sans réseau ni clé. Pour travailler sur
un vrai projet, installez le binaire puis lancez `harness` depuis son dossier.
**F10** choisit le fournisseur ; **Ctrl+K** retrouve toutes les commandes.

```bash
cargo install --locked --path crates/tui
harness --provider ollama --read-only
harness --provider openai --read-only -p "Résume README.md"
harness --help
```

## Providers

Dans **F10**, sélectionnez un profil. Si sa clé manque, le studio ouvre un
champ masqué. La clé reste en mémoire, en dehors de l'historique et de
`workspace.json`. Le premier prompt effectue la requête. Pour réutiliser une
clé au démarrage ou avec un bot planifié, exportez la variable correspondante.
Une fois la clé saisie, le studio interroge la liste des modèles du provider
(`GET /models`, ou `/api/tags` pour Ollama) en tâche de fond. `/model` ouvre la
liste des modèles détectés : ↑/↓ pour naviguer, Entrée pour ouvrir un onglet
avec ce modèle. `/model <nom>` va directement au modèle nommé ; F10 les liste
aussi. Une détection qui échoue reste une notice : la session garde son modèle
par défaut.

| Profil | Modèle par défaut | Clé |
|---|---|---|
| `ollama` | `qwen3.5:9b-q4_K_M` | serveur local sur le port 11434 |
| `openai` | `gpt-4o-mini` | `OPENAI_API_KEY` |
| `anthropic` | `claude-sonnet-4-6` | `ANTHROPIC_API_KEY` |
| `deepseek` | `deepseek-v4-flash` | `DEEPSEEK_API_KEY` |
| `mistral` | `mistral-small-latest` | `MISTRAL_API_KEY` |
| `zai` | `glm-4.7` | `ZAI_API_KEY` |
| `mock` | `mock-1` | hors ligne |

Ollama utilise `/api/chat`. Les profils distants utilisent Chat Completions
en streaming, dont la [couche de compatibilité Anthropic](https://platform.claude.com/docs/en/api/openai-sdk).
Pour un modèle précis, utilisez `/model mistral-large-latest`,
`/providers mistral mistral-large-latest`, `--model` ou `MISTRAL_MODEL`.
Chaque profil accepte aussi son propre
`<PROFIL>_BASE_URL`. Choisissez un modèle qui prend en charge les outils.

Variables utiles : `HARNESS_PROVIDER`, `HARNESS_MODEL`,
`HARNESS_MODE` (`read-only|default|accept|auto`), `HARNESS_CONTEXT_BUDGET`,
`HARNESS_MAX_STEPS`, `OLLAMA_BASE_URL`, `OPENAI_API_KEY`, `OPENAI_BASE_URL`.
Voir `.env.example` (les variables doivent être exportées dans le shell).
Pour Ollama, fixer `OLLAMA_CONTEXT_LENGTH` au-dessus du budget total.
La réserve de sortie est déduite de ce budget.

`/clear` efface les messages de la session active, le transcript et l'historique
de saisie. Le prompt système reste en mémoire. Les statistiques d'usage, les
notes et le journal `/bash` sont conservés. `--no-session` désactive la
persistance et la reprise des conversations. Les réglages du studio et les
artefacts enregistrés explicitement restent disponibles.

## Studio

Lancer `cargo run -- --provider mock` pour explorer l'interface sans modèle.
Le dossier de lancement (ou `--cwd`) est la racine du projet. **F4 → Parcourir
les dossiers → Ouvrir ici** change de racine. Les sessions ouvertes, les
conversations récentes (`◷`) et les outils affichés se rapportent au projet
actif. Les autres projets continuent en arrière-plan et restent accessibles
par F4. La molette fait défiler la liste des sessions.

**Ctrl+B** ou le chevron en haut à gauche replie et déplie la colonne.
Elle apparaît par défaut à partir de 92 colonnes et peut être ouverte dès
64 colonnes sur 20 lignes. **Ctrl+K** ouvre le menu même sur un petit écran. Taper pour filtrer,
utiliser ←/→ pour changer de rubrique, ↑/↓ pour choisir, Entrée pour ouvrir et
Échap pour revenir. La souris fonctionne aussi dans les listes et les palettes.

| Accès | Fonction |
|---|---|
| F1 ou `/menu` | Commandes, dont permissions, contexte, compaction et outils |
| F2 ou `/tabs` | Onglets du projet ; limite de 32 moteurs pour tout le studio, bots inclus |
| F3 ou `/sessions` | Conversations du projet ; `/resume <préfixe>` accepte un préfixe unique |
| F4 ou `/project` | Dossiers ouverts, favoris et navigateur de dossiers |
| F5 ou `/artifact` | Textes du projet et textes globaux |
| F6 ou `/workflow` | Enchaînements de prompts |
| F7 ou `/hook` | Réactions aux événements |
| F8 ou `/bot` | Exécution, suspension et activation des bots |
| F9 ou `/settings` | Thème, permissions, modèle, limites de contexte, d'étapes et de sortie des outils |
| F10 ou `/providers` | Choisir le fournisseur, détecter ses modèles et ouvrir une session |
| F11 ou `/skill` | Créer, modifier ou lancer des instructions réutilisables |
| F12 ou `/subagent` | Déléguer une mission et naviguer entre parent et enfants |
| Alt+↑/↓ ou `/steps` | Parcourir les étapes exécutées dans l'onglet, sans les relancer |

**Maj+Tab** change les permissions de l'onglet au repos. Le mode apparaît
dans l'en-tête : `read-only` (lecture), `default` (écritures et shell sur
approbation), `accept` (éditions autorisées), `auto` (approbations limitées
aux opérations sensibles). Les bots restent en lecture seule ; un sous-agent
démarre en lecture seule et n'obtient un autre mode qu'après votre confirmation.
Les autres réglages ouvrent un nouvel onglet : `/settings steps 12`,
`/settings budget 24000`, `/settings output 10000` (caractères par outil).
Ils s'appliquent à cette session et à celles créées depuis celle-ci.

**F9 → Thème** ou `/theme` ouvre un aperçu en direct. Parcourez les dix palettes
avec ↑/↓ ou la souris. Entrée conserve le choix dans `workspace.json` pour tous
les projets ; Échap rétablit le thème précédent. Les thèmes sombres sont Menthe,
Minuit, Prune, Braise, Forêt, Carbone et Lagune ; les clairs, Papier, Glacier et Rose.

**Ctrl+N** ouvre un brouillon ; **Alt+←/→** change d'onglet dans le projet ; **Alt+W** ferme
l'onglet courant quand son moteur est au repos. Les autres sessions
continuent pendant la navigation. Chaque onglet conserve sa saisie, sa sélection
et ses approbations. `?` signale une approbation en attente. **Ctrl+C** efface
la saisie ou, si elle est vide, interrompt le tour actif. **Ctrl+Q** quitte le studio.
`@` ouvre la complétion des fichiers du projet, y compris avec AltGr.

La conversation n'est enregistrée qu'au premier message envoyé au modèle.
Dans **F3**, cliquez sur **Archiver** (`Ctrl+A`) pour déplacer une conversation
dans le sous-dossier `archive` des sessions. **Archives** ou `/archives` permet
de la restaurer. Le bouton **×** (`Ctrl+D`) demande confirmation avant la
suppression définitive. Fermez d'abord les sous-agents et terminez les tours en cours.

Les résultats `read_file` arrivent repliés, même à la reprise d'une session.
Cliquez sur le titre `▸` pour afficher le contenu, puis sur `▾` pour le replier.
**Ctrl+O** bascule le dernier bloc visible, lecture ou diff.

Les réponses du modèle sont rendues en Markdown : titres, listes (cases à
cocher comprises), citations, blocs de code, gras, italique, code inline,
liens et séparateurs sont stylés dans le transcript. Le texte n'est jamais
réécrit : les marqueurs restent, atténués, donc la sélection et la copie
donnent exactement ce qui est affiché.

Dans les listes F4 à F8 et F11, **Ctrl+E** prépare une modification et **Ctrl+D**
prépare le retrait de l'élément sélectionné. Relire la commande et valider avec
Entrée. Les noms utilisent lettres, chiffres, point, tiret ou `_`, sans espace.

### Projets et artefacts

```text
/project add labo
/project cd ../mon dossier
/project open labo
/project add docs ../mon dossier
/project open docs
/artifact set global:style Réponds en français, avec des exemples courts.
/artifact set objectif Comparer les deux formats de journal.
/artifact use objectif Établis un plan de test.
/artifact save plan
/artifact show plan
```

Sans chemin, `add` enregistre le dossier courant. `cd` accepte un chemin absolu
ou relatif au projet, sans créer de favori. `open` rejoint le dernier onglet principal du
projet ou en ouvre un avec son propre `AGENTS.md`, sa complétion `@` et ses
sessions `.harness/sessions`. `/project rm docs` retire seulement le raccourci.
Le dossier canonique identifie le projet, même avec plusieurs alias.

`save` enregistre la dernière réponse ; `set` écrit ou remplace un texte.
`show` l'affiche localement ; `use` (Ctrl+U dans F5) l'envoie avec une question
au modèle. Utiliser `global:nom` pour partager un artefact entre projets.
Les données sont enregistrées en JSON dans `~/.harness/workspace.json`
(`%USERPROFILE%\.harness` sous Windows), ou sous `HARNESS_HOME` si défini.

### Skills et sous-agents

```text
/subagent Repère les tests de reprise de session et liste les cas manquants.
/skill set revue Pour chaque anomalie, cite le fichier, le risque et un test. {{input}}
/skill run revue Examine crates/harness/src/session.rs
/workflow set lecture Lis {{input}} et vérifie les cas limites.
/bot set relecteur lecture on action:revue
/bot skill relecteur revue
/emit revue crates/harness/src/session.rs
```

Un **skill** est un texte d'instructions enregistré par projet. `{{input}}`
reçoit la demande, ou chaque prompt du workflow si le skill est lié à un bot.
Sans marqueur, le studio ajoute la demande à la suite. F8 propose le lien
pour chaque bot. `/bot skill relecteur -` le retire ; `/skill rm revue`
supprime ensuite le skill.

Un **sous-agent** hérite du projet et du modèle, avec une conversation séparée.
`/subagent <mission>` laisse la main au parent et affiche le rapport dans son
transcript. Le modèle peut aussi appeler l'outil `subagent` en TUI : il reçoit
alors le rapport comme résultat d'outil pour poursuivre son travail. F12 montre
la progression et permet de rejoindre un enfant ou son parent. Les enfants
ne délèguent pas et ne déclenchent pas les automatismes du projet.

Par défaut, l'enfant est en **lecture seule**. `/subagent accept <mission>`
(ou `default`, `auto`, `inherit`) lui donne un autre mode, choisi par vous.
Quand c'est le modèle qui demande un mode plus large, le studio affiche une
confirmation y/n dans la session parente : même en mode `auto`, un sous-agent
n'obtient aucune permission supplémentaire sans votre accord. Un refus revient
au modèle comme erreur d'outil. L'enfant ne peut pas élargir son mode lui-même.

### Workflows, hooks et bots

La colonne affiche les sous-agents de la session active et les étapes de ses
workflows (`▶` en cours, `✓` terminée, `×` interrompue). Cliquez sur une étape
pour retrouver son passage dans la conversation. `/steps 0` revient au direct.
Ces repères restent disponibles jusqu'à `/clear` ou la fermeture de l'onglet.

```text
/workflow set revue Lis {{input}} selon ces règles : {{artifact:global:style}} |> Résume les problèmes par priorité.
/workflow run revue README.md
/hook set archive workflow:revue save rapport
/hook set alerte error notify Tour interrompu : {{input}}
/bot set quotidien revue cron 0 9 * * 1-5
/bot set publication revue on action:livraison
/emit livraison README.md
/bot pause quotidien
/bot start quotidien
/bot run quotidien README.md
```

- Un workflow enchaîne 1 à 16 prompts dans la même conversation. Séparateur :
  ` |> ` avec espaces. `{{input}}` reçoit le texte de lancement ou de l'événement,
  `{{last}}` la réponse précédente et `{{artifact:nom}}` un artefact. Tous les
  artefacts référencés sont vérifiés avant le premier envoi. Un arrêt du moteur
  ou une interruption annule les étapes restantes.
- `/hook set nom événement action` accepte `notify texte`, `save nom` (artefact
  local) ou `emit nom` (signal aux bots `action:nom`). Événements : `open`,
  `submit`, `done` (fin du tour ou de la chaîne), `error`, `clear`, `tool:nom`
  (succès, aperçu), `artifact:nom`, `workflow:nom` et `action:nom`. Les hooks
  ne s'appellent pas récursivement. Un bot peut enregistrer sa réponse via
  un hook mais ne déclenche pas d'autre bot.
- Chaque bot utilise une nouvelle conversation **en lecture seule**, séparée
  de la conversation source. Son onglet affiche la dernière exécution ; les
  précédentes restent dans F3 si la persistance est active. Un lancement en
  cours n'est pas doublé dans le studio. `pause` suspend les déclenchements
  automatiques. Supprimer avec `/bot rm nom`, `/hook rm nom`, `/workflow rm nom`
  ou `/artifact rm nom`. Retirer les bots liés avant de supprimer un workflow.
- Cron en **UTC** : minute, heure, jour du mois, mois, jour de semaine
  (dimanche 0 ou 7). Valeurs numériques, `*`, listes, plages et pas (`*/15`).
  L'exemple démarre à 09:00 du lundi au vendredi. Le studio traite les minutes
  à venir des projets ouverts, sans rattrapage des minutes manquées.

Pour fonctionner **sans TUI**, construire avec `cargo build --release`, puis
inviter cron ou le Planificateur de tâches Windows à lancer la première commande
chaque minute. La seconde permet de relier une action externe à un bot.

```text
harness --cwd "/chemin/du/projet" --tick
harness --cwd "/chemin/du/projet" --emit livraison
```

Ces commandes utilisent le provider configuré pour le processus. `--tick` fait
un seul passage. Un verrou par projet et par bot évite les doubles départs cron
entre le studio et le planificateur partageant le même `HARNESS_HOME`.

> L'implémentation **TypeScript** d'origine (pédagogique, zéro dépendance npm,
> `src/`) et ses 145 tests vivent sur la branche
> [`archive/ts`](https://github.com/CLVwp/harness-lab/tree/archive/ts), avec les
> démos numérotées (`demos/`) et les 13 fiches de cours (`docs/`, du protocole
> HTTP brut à la TUI). `main` ne contient que Rust.

## Décisions (et pourquoi)

- **Pas de runtime async applicatif.** `reqwest::blocking` et un thread par
  moteur. Le studio traite les événements de chaque onglet via `mpsc`.
- **Un provider pousse les événements dans un callback** (`Emit`) au lieu de
  renvoyer un stream. `ControlFlow::Break` = annulation, sans `AbortSignal`, sans
  future à faire voyager.
- **`BTreeMap` pour les tool calls** : les modèles locaux annoncent parfois
  l'index 1 avant l'index 0 ; l'ordre de sortie est celui des index, pas celui
  d'arrivée.
- **Lectures parallèles** : jusqu'à quatre appels consécutifs en lecture seule
  déjà autorisés, dans une même réponse du modèle. Chaque écriture, commande
  shell ou demande d'approbation sépare les lots. Les résultats restent attachés
  à leurs identifiants et sont restitués dans l'ordre demandé.
- **Le décodage des entrées n'est plus écrit à la main.** `crossterm` livre des
  `KeyEvent`/`MouseEvent` complets (SGR, X10, urxvt, collage bracketté) : les
  440 lignes de `cli/screen.ts` et ses trois tours de bugs disparaissent.
- **Le transcript est pré-recoupé par nous** (une ligne d'écran = un index de
  ligne de transcript). C'est ce qui rend la sélection à la souris exacte au
  caractère, sans dépendre du repliement de `Paragraph`.
- **Peu de dépendances** : `serde`, `serde_json`, `regex`, `reqwest` (rustls),
  `ratatui`. L'analyse des arguments, le base64 d'OSC52 et les dates ISO sont
  écrits à la main (~150 lignes au total).

## Les couches

| Couche | Module | Rôle |
|---|---|---|
| 1 — protocole | `core::providers::{http,ollama,openai}` | un POST lu ligne à ligne, deux dialectes ramenés à un seul flux |
| 1 — vocabulaire | `core::types` | messages, événements, `Provider` (le contrat) |
| 2 — erreurs | `core::errors` | kinds classés (réessayable ou non), HTTP compris |
| 2 — réassemblage | `core::accumulate` | les deltas JSON deviennent des `ToolCall` complets |
| 3 — fabrique | `core::providers::create_provider` | profils, modèles, URL et transports |
| 4 — outils | `harness::tools::{fs,search,bash}` | lire, écrire, éditer, lister, supprimer, glob, grep, bash |
| 5 — prompt / plateforme | `harness::{prompt,platform}` | ce que le modèle sait de son environnement |
| 6 — boucle | `harness::agent` | appels, outils, permissions, contexte, persistance |
| 7 — permissions | `harness::permissions` | allow / ask / deny + escalade sur commande sensible |
| 7 — retry | `harness::retry` | délai exponentiel plafonné et déterministe ; un flux commencé n'est jamais rejoué |
| 8 — contexte | `harness::{context,tokens}` | troncature marquée, suppression de segments, calibrage |
| 8 — compaction | `harness::compaction` | les vieux tours deviennent un résumé (`/compact`) |
| 9 — session | `harness::session` | JSONL append-only, reprise, journal bash |
| 9 — espace | `harness::workspace` | projets, artefacts, hooks, workflows, cron UTC |
| 10 — commandes | `tui::commands` | `/help /mode /tools /context /compact /clear /sessions /resume /bash /io /ssd /exit` |
| 10 — TUI | `tui::{app,ui,transcript,markdown,clipboard}` | état, rendu Markdown, sélection au caractère, OSC 52 |
| 10 — entrée | crossterm | **supprimé** : plus de parseur de séquences écrit à la main |

## Architecture du crate `tui`

```
main.rs        boucle crossterm, rendu si `dirty`
studio.rs      onglets, menus, commandes d'espace, événements et bots
cli.rs         analyse des arguments (TUI, -p, --tick, --emit)
config.rs      environnement -> AppConfig
engine.rs      thread moteur : Agent + outils + session + approbations
commands.rs    les `/` : elles pilotent l'agent, elles ne parlent pas au modèle
app.rs         état (saisie, historique, sélection, scroll, approbation en attente)
ui.rs          navigation, accueil, transcript, palette, saisie et état
markdown.rs    rendu Markdown sans dépendance : style seul, texte intact
transcript.rs  recoupage maison (largeur visible, sélection au caractère)
clipboard.rs   OSC52 (base64 maison), puis clip/pbcopy en repli
```

L'UI ne touche jamais l'`Agent` : elle envoie une ligne, elle reçoit des
événements. `Ctrl+C` passe par un `Arc<AtomicBool>` partagé. L'annulation est
coopérative : une lecture HTTP bloquée doit rendre la main avant que le moteur
puisse traiter l'interruption.

## Ce que les tests vérifient

```bash
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo fmt --check
```

- `core` : accumulation des tool calls, flux SSE/NDJSON, classification
  d'erreurs HTTP, fabrique de providers, transport (URL invalide → erreur, pas
  de panique).
- `harness` : outils (un outil ne panique pas, il renvoie `is_error`),
  permissions, troncature de contexte (message marqué, sinon boucle infinie),
  retry (flux commencé jamais rejoué), session JSONL, compaction, boucle
  d'agent bout en bout avec le provider mock.
- `tui` : saisie/curseur/historique, sélection souris au caractère, scroll
  borné, rendu 3 zones, **aller-retour complet par le moteur réel**
  (`Engine::spawn` + mock + session écrite sur disque) et réponse retrouvée dans
  le cadre peint, commandes, arguments de la ligne de commande.
