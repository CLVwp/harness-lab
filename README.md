# harness-lab — agent de code en couches (Rust)

Un harness d'agent de code lisible de bout en bout : providers réels (Ollama
NDJSON, OpenAI SSE), boucle d'agent, 8 outils, permissions, contexte, sessions,
compaction et une TUI ratatui. **Zéro runtime async** : `reqwest::blocking`, un
thread pour le moteur, deux canaux `mpsc` vers l'écran.

```bash
cargo run                            # TUI (terminal interactif)
cargo run -- -p "lis README.md"      # mode non interactif : réponse sur stdout
cargo run -- --help                  # tous les drapeaux
cargo test --locked                  # tests hors ligne, provider mock
cargo clippy --all-targets           # 0 warning
```

Variables utiles : `HARNESS_PROVIDER` (`ollama|openai|mock`), `HARNESS_MODEL`,
`HARNESS_MODE` (`read-only|default|accept|auto`), `HARNESS_CONTEXT_BUDGET`,
`HARNESS_MAX_STEPS`, `OLLAMA_BASE_URL`, `OPENAI_API_KEY`, `OPENAI_BASE_URL`.
Voir `.env.example` (les variables doivent être exportées dans le shell).
Pour Ollama, fixer `OLLAMA_CONTEXT_LENGTH` au-dessus du budget total.
La réserve de sortie est déduite de ce budget.

`/clear` efface les messages de la session active, le transcript et l'historique
de saisie. Le prompt système reste en mémoire. Les statistiques d'usage, les
notes et le journal `/bash` sont conservés. `--no-session` désactive la
persistance et la reprise.

> L'implémentation **TypeScript** d'origine (pédagogique, zéro dépendance npm,
> `src/`) et ses 145 tests vivent sur la branche
> [`archive/ts`](https://github.com/CLVwp/harness-lab/tree/archive/ts), avec les
> démos numérotées (`demos/`) et les 13 fiches de cours (`docs/`, du protocole
> HTTP brut à la TUI). `main` ne contient que Rust.

## Décisions (et pourquoi)

- **Pas de runtime async.** `reqwest::blocking` + un thread pour l'agent + `mpsc`
  vers l'UI. 90 % de la complexité d'un agent Rust vient de tokio pour un
  bénéfice nul quand il y a un seul utilisateur devant un seul écran.
- **Un provider pousse les événements dans un callback** (`Emit`) au lieu de
  renvoyer un stream. `ControlFlow::Break` = annulation, sans `AbortSignal`, sans
  future à faire voyager.
- **`BTreeMap` pour les tool calls** : les modèles locaux annoncent parfois
  l'index 1 avant l'index 0 ; l'ordre de sortie est celui des index, pas celui
  d'arrivée.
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
| 3 — fabrique | `core::providers::create_provider` | un seul endroit connaît les trois providers |
| 4 — outils | `harness::tools::{fs,search,bash}` | lire, écrire, éditer, lister, supprimer, glob, grep, bash |
| 5 — prompt / plateforme | `harness::{prompt,platform}` | ce que le modèle sait de son environnement |
| 6 — boucle | `harness::agent` | appels, outils, permissions, contexte, persistance |
| 7 — permissions | `harness::permissions` | allow / ask / deny + escalade sur commande sensible |
| 7 — retry | `harness::retry` | délai exponentiel plafonné et déterministe ; un flux commencé n'est jamais rejoué |
| 8 — contexte | `harness::{context,tokens}` | troncature marquée, suppression de segments, calibrage |
| 8 — compaction | `harness::compaction` | les vieux tours deviennent un résumé (`/compact`) |
| 9 — session | `harness::session` | JSONL append-only, reprise, journal bash |
| 10 — commandes | `tui::commands` | `/help /mode /tools /context /compact /clear /sessions /resume /bash /io /ssd /exit` |
| 10 — TUI | `tui::{app,ui,transcript,clipboard}` | état, rendu, sélection au caractère, OSC 52 |
| 10 — entrée | crossterm | **supprimé** : plus de parseur de séquences écrit à la main |

## Architecture du crate `tui`

```
main.rs        boucle crossterm, drain du canal, rendu si `dirty`
cli.rs         analyse des arguments (TUI ou mode -p)
config.rs      environnement -> AppConfig
engine.rs      thread moteur : Agent + outils + session + approbations
commands.rs    les `/` : elles pilotent l'agent, elles ne parlent pas au modèle
app.rs         état (saisie, historique, sélection, scroll, approbation en attente)
ui.rs          3 zones : transcript / saisie / état
transcript.rs  recoupage maison (largeur visible, sélection au caractère)
clipboard.rs   OSC52 (base64 maison), puis clip/pbcopy en repli
```

L'UI ne touche jamais l'`Agent` : elle envoie une ligne, elle reçoit des
événements. `Ctrl+C` passe par un `Arc<AtomicBool>` partagé. L'annulation est
coopérative : une lecture HTTP bloquée doit rendre la main avant que le moteur
puisse traiter l'interruption.

## Ce que les tests vérifient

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
