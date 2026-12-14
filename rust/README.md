# Portage Rust — état

Le portage vit dans `rust/` et **remplace** la version TypeScript pour l'usage
quotidien : providers réels (Ollama NDJSON, OpenAI SSE), boucle d'agent, outils,
permissions, sessions, compaction, TUI. Le TS reste dans `src/` comme référence
pédagogique et comme spec de comportement.

```bash
cd rust
cargo run                            # TUI (terminal interactif)
cargo run -- -p "lis README.md"      # mode non interactif : réponse sur stdout
cargo run -- --help                  # tous les drapeaux
cargo test                           # 95 tests, hors ligne
cargo clippy --all-targets           # 0 warning
```

Variables utiles : `HARNESS_PROVIDER` (`ollama|openai|mock`), `HARNESS_MODEL`,
`HARNESS_MODE` (`read-only|default|accept|auto`), `HARNESS_CONTEXT_BUDGET`,
`HARNESS_MAX_STEPS`, `OLLAMA_BASE_URL`, `OPENAI_API_KEY`, `OPENAI_BASE_URL`.

## Décisions (et pourquoi)

- **Pas de runtime async.** `reqwest::blocking` + un thread pour l'agent + `mpsc`
  vers l'UI. 90 % de la complexité d'un agent Rust vient de tokio pour un
  bénéfice nul quand il y a un seul utilisateur devant un seul écran.
- **Un provider pousse les evenements dans un callback** (`Emit`) au lieu de
  renvoyer un stream. `ControlFlow::Break` = annulation, sans `AbortSignal`, sans
  future à faire voyager.
- **`BTreeMap` pour les tool calls** : les modeles locaux annoncent parfois
  l'index 1 avant l'index 0 ; l'ordre de sortie est celui des index, pas celui
  d'arrivée.
- **Le décodage des entrées n'est plus écrit à la main.** `crossterm` livre des
  `KeyEvent`/`MouseEvent` complets (SGR, X10, urxvt, collage bracketté) : les
  440 lignes de `cli/screen.ts` et ses trois tours de bugs disparaissent.
- **Le transcript est pré-recoupé par nous** (une ligne d'écran = un index de
  ligne de transcript). C'est ce qui rend la sélection à la souris exacte au
  caractère, sans dépendre du repliement de `Paragraph`.
- **Zéro dépendance en dehors du workspace** : `serde`, `serde_json`, `regex`,
  `reqwest` (rustls), `ratatui`. L'analyse des arguments, le base64 d'OSC52 et
  les dates ISO sont écrits à la main (~150 lignes au total).

## Correspondance des couches TS → Rust

| Couche TS | Fichier TS | Module Rust | État |
|---|---|---|---|
| 1 — vocabulaire | `core/types.ts` | `core::types` | fait |
| 2 — erreurs typées | `core/errors.ts` | `core::errors` | fait (classification HTTP incluse) |
| 2 — réassemblage | `core/accumulate.ts` | `core::accumulate` | fait |
| 3 — provider mock | `core/providers/mock.ts` | `core::providers::mock` | fait |
| 3 — ollama | `core/providers/ollama.ts` | `core::providers::ollama` | fait (`num_ctx`, `think`) |
| 3 — openai | `core/providers/openai.ts` | `core::providers::openai` | fait (SSE, deltas indexés) |
| 3 — fabrique | `core/providers/index.ts` | `core::providers::create_provider` | fait |
| 3 — transport | `fetch` | `core::providers::http` | fait (POST bloquant, ligne à ligne) |
| 4 — outils | `harness/tools/*` | `harness::tools::{fs,search,bash}` | fait (8 outils) |
| 5 — prompt / platform | `harness/{prompt,platform}.ts` | `harness::{prompt,platform}` | fait |
| 5 — args / validation | `harness/{args,validate}.ts` | `harness::{args,validate}` | fait |
| 6 — boucle agent | `harness/agent.ts` | `harness::agent` | fait |
| 7 — permissions | `harness/permissions.ts` | `harness::permissions` | fait (+ approbation dans la TUI) |
| 7 — retry | `harness/retry.ts` | `harness::retry` | fait (un flux commencé n'est jamais rejoué) |
| 8 — contexte / tokens | `harness/{context,tokens}.ts` | `harness::{context,tokens}` | fait (3 passes) |
| 8 — compaction | `harness/compaction.ts` | `harness::compaction` | fait (`/compact`) |
| 9 — session | `harness/session.ts` | `harness::session` | fait (JSONL, reprise, log bash) |
| 10 — commandes `/` | `cli/commands.ts` | `tui::commands` | fait (/help /mode /tools /context /compact /clear /sessions /resume /bash /io /ssd /exit) |
| 10 — rendu | `cli/render.ts` | `tui::ui` | fait (ratatui) |
| 10 — saisie/touches | `cli/screen.ts` | **supprimé** : crossterm décode | — |
| 10 — écran | `cli/tui*.ts` | `tui::{app,transcript}` | fait |
| 10 — point d'entrée | `main.ts` | `tui::{main,cli,engine}` | fait (TUI + `-p` + drapeaux) |

Deux écarts assumés, tous les deux documentés dans le code :

- **`harness/io.ts` (garde-fou d'écritures disque) n'est pas porté** : `/io` le
  dit explicitement plutôt que d'afficher un compteur vide.
- **Le bloc de réflexion n'est pas peint dans la TUI** : il double le texte
  utile et rend la sélection pénible. Il reste écrit dans la session JSONL.

## Architecture du crate `tui`

```
main.rs     boucle d'événements crossterm, drain du canal, rendu si `dirty`
cli.rs      analyse des arguments (TUI ou mode -p)
config.rs   environnement -> AppConfig
engine.rs   thread moteur : Agent + outils + session + approbations
commands.rs les `/` : elles pilotent l'agent, elles ne parlent pas au modèle
app.rs      état (saisie, historique, sélection, scroll, approbation en attente)
ui.rs       3 zones : transcript / saisie / état
transcript.rs  recoupage maison (largeur visible, sélection au caractère)
clipboard.rs   OSC52 (base64 maison), puis clip/pbcopy en repli
```

L'UI ne touche jamais l'`Agent` : elle envoie une ligne, elle reçoit des
événements. C'est la même séparation qu'en TS, mais sans `Promise` nulle part.

## Ce que les tests vérifient

- `core` (18) : accumulation des tool calls, flux SSE/NDJSON, classification
  d'erreurs HTTP, fabrique de providers, transport (URL invalide → erreur, pas
  de panique).
- `harness` (60) : outils (un outil ne panique pas, il renvoie `is_error`),
  permissions, troncature de contexte (message marqué, sinon boucle infinie),
  retry (flux commencé jamais rejoué), session JSONL, compaction, boucle
  d'agent bout en bout avec le provider mock.
- `tui` (17) : saisie/curseur/historique, sélection souris au caractère,
  scroll borné, rendu 3 zones, **aller-retour complet par le moteur réel**
  (`Engine::spawn` + mock + session écrite sur disque), commandes, arguments.
