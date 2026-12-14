# harness-lab

[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Node](https://img.shields.io/badge/node-%E2%89%A522.18-339933.svg)](https://nodejs.org)
[![Dependencies](https://img.shields.io/badge/dependencies-0-success.svg)]()

**Un agent de code open source, construit en couches, zéro dépendance npm.**

Node 22.18+ exécute le TypeScript nativement : clone, lance, c'est parti.

harness-lab transforme un simple modèle d'inférence (`messages -> texte`) en
collaborateur de code : protocole provider normalisé, outils avec permissions,
boucle agent, gestion du contexte et des sessions, retries, TUI. Il tourne en
local avec **Ollama** ou avec **n'importe quelle API compatible OpenAI**.

```bash
git clone https://github.com/CLVwp/harness-lab.git
cd harness-lab
node demos/05-boucle.ts    # démo hors ligne, sans modèle (provider mock)
npm start                  # REPL interactif (TUI) avec Ollama
```

## Démarrage avec un vrai modèle

### Ollama (local, gratuit)

```bash
OLLAMA_CONTEXT_LENGTH=32768 ollama serve   # monte num_ctx (defaut: 4096), verifier avec `ollama ps`
ollama pull qwen3.5:9b-q4_K_M               # tools + thinking, 262144 tokens natifs
cp .env.example .env                        # puis adapter HARNESS_MODEL
npm start
```

### API externe compatible OpenAI

Un seul provider (`openai`) couvre tous les endpoints au format
`POST {baseUrl}/chat/completions` — il suffit de changer l'URL, le modèle et
la clé :

| Provider | `--base-url` | Exemple de modèle |
|---|---|---|
| OpenAI | `https://api.openai.com/v1` | `gpt-4o-mini` |
| Mistral | `https://api.mistral.ai/v1` | `mistral-large-latest` |
| DeepSeek | `https://api.deepseek.com/v1` | `deepseek-chat` |
| Z.AI (GLM) | `https://api.z.ai/api/coding/paas/v4` | `glm-4.7` |
| Google Gemini | `https://generativelanguage.googleapis.com/v1beta/openai/` | `gemini-3-flash-preview` |
| Anthropic (endpoint compat) | `https://api.anthropic.com/v1/` | `claude-sonnet-4-5` |
| Groq | `https://api.groq.com/openai/v1` | `openai/gpt-oss-120b` |
| Ollama `/v1` | `http://localhost:11434/v1` | au choix |
| vLLM / LM Studio local | `http://localhost:1234/v1` | au choix |

```bash
node src/main.ts --provider openai \
  --base-url https://api.deepseek.com/v1 \
  --model deepseek-chat \
  --api-key "$DEEPSEEK_API_KEY"
```

Ou via `.env` (chargé nativement par Node, aucune dépendance) :

```bash
HARNESS_PROVIDER=openai
OPENAI_BASE_URL=https://api.deepseek.com/v1
OPENAI_MODEL=deepseek-chat
OPENAI_API_KEY=sk-...
```

> La clé est toujours lue dans `OPENAI_API_KEY` (ou `--api-key`), quel que soit
> le fournisseur : mettez-y la clé du provider choisi.

Mode non interactif (comme `claude -p`) :

```bash
node src/main.ts -p "ajoute une fonction mul dans src/calc.py et vérifie" --yolo
```

## Le parcours d'apprentissage

Chaque couche = un module + une démo exécutable + un chapitre. L'ordre compte :
on ne peut pas gérer le contexte avant de savoir streamer.

| # | Couche | Code | Démo | Chapitre |
|---|--------|------|------|----------|
| 1 | Protocole provider (NDJSON / SSE) | `src/core/providers/` | `01`, `02` | `docs/01-protocole.md` |
| 2 | Normalisation du flux | `src/core/types.ts`, `accumulate.ts` | `03` | `docs/02-normalisation.md` |
| 3 | Outils (schémas, exécution, bornage) | `src/harness/tools/` | `04` | `docs/03-outils.md` |
| 4 | Boucle agent | `src/harness/agent.ts` | `05` | `docs/04-boucle.md` |
| 5 | Contexte (tokens, troncature, compaction) | `context.ts`, `tokens.ts`, `compaction.ts` | `06` | `docs/05-contexte.md` |
| 6 | Robustesse (retry, classification, timeout, abort) | `errors.ts`, `retry.ts` | `07` | `docs/06-robustesse.md` |
| 7 | Sessions + budget | `session.ts`, `budget.ts` | `08` | `docs/07-sessions.md` |
| 8 | Permissions | `permissions.ts` | — | `docs/08-permissions.md` |
| 9 | CLI / REPL / rendu | `src/cli/render.ts`, `repl.ts` | — | `docs/09-cli.md` |
| 10 | TUI (clavier, souris, palette, barre d'etat) | `src/cli/screen.ts`, `tui-model.ts`, `tui.ts`, `ansi.ts` | — | `docs/12-tui.md` |
| 11 | Suite : ce qui manque pour un vrai produit | — | — | `docs/10-comparaison.md` |

Exercices par couche : `docs/11-exercices.md`.

## Carte du dépôt

```
src/
  core/            # couches 1-2 : protocole et vocabulaire interne
    types.ts       # Message, ToolCall, ProviderEvent, Provider  <- le contrat
    errors.ts      # classification des erreurs
    accumulate.ts  # reassemblage des tool calls en streaming
    providers/     # ollama.ts, openai.ts, mock.ts
  harness/         # couches 3-8 : le harness proprement dit
    agent.ts       # la boucle
    context.ts     # troncature par 3 passes
    compaction.ts  # resume LLM des vieux tours
    tokens.ts      # estimation + calibration
    retry.ts       # backoff + jitter, streaming non rejouable
    session.ts     # persistance JSONL (bufferisee, flush par tour)
    io.ts          # garde-fou I/O : compte les octets ecrits, detecte les hot files
    budget.ts      # plafond de tokens
    platform.ts    # OS + shell utilises par bash, detectes une fois (cache)
    permissions.ts # allow / ask / deny + escalation
    prompt.ts      # prompt systeme + AGENTS.md
    args.ts        # reparation du JSON des tool calls
    validate.ts    # validation des arguments contre le schema
    tools/         # read/write/edit/delete/list/glob/grep/bash
  cli/             # couches 9-10 : rendu, slash commands, REPL, TUI
  config.ts        # env + flags -> config resolue
  main.ts          # assemblage
demos/             # une demo par couche, executable seule
tests/             # node:test (108 tests, mock provider)
docs/              # un chapitre par couche
```

## Commandes

```bash
npm start                 # REPL interactif
npm run print -- "..."    # mode non interactif
npm test                  # 108 tests, hors ligne
npm run demo:5            # une couche a la fois (demo:1 .. demo:8)
```

Dans le REPL : `/help`, `/tools`, `/mode`, `/context`, `/compact`, `/clear`, `/sessions`, `/io`, `/bash`, `/ssd`, `/exit`.
Ctrl+C interrompt une génération sans tuer le processus.

Options utiles : `--mode <default|accept|auto|read-only>` (alias `--yolo`,
`--read-only`), `--max-steps`, `--context-budget`, `--token-budget`,
`--resume <id>`, `--no-session`, `--show-reasoning`.

La ligne de prompt tient l'etat sous les yeux, et `/mode` le change a chaud :

```
[ollama/qwen3.5:9b-q4_K_M · ~2100/30000 tok · default] ›
```

## La TUI

Sur un vrai terminal, `npm start` ouvre une TUI (ecran alternatif) : transcript
defilant, palette de commandes au `/`, et une barre d'etat qui ne bouge pas.

```
▸ bash(command: mkdir test)
  ✓ code de sortie: 0 [3431 ms]
› /context   état du contexte, du budget et des permissions
  /compact   résume les vieux tours via le modèle
› /co
default · ollama/qwen3.5:9b-q4_K_M · contexte ~2100/30000 ██░░░░ · session 3f2a1c
```

| Geste | Effet |
|---|---|
| `↑` `↓` | palette si ouverte, sinon historique |
| `Tab` | complete la commande selectionnee |
| clic sur une commande | la selectionne et l'execute |
| molette, `PageUp`/`PageDown` | defile le transcript |
| **glisser la souris** | sélectionne du texte **au caractère**, copié au relâché (OSC 52 + `clip`/`pbcopy` selon l'OS) |
| **`Ctrl+Shift+V`** | colle (bracketed paste) |
| **clic sur un bloc replié** | déplie / replie (sorties d'outils longues, thinking) |
| `Ctrl+C` | interrompt la generation (ou quitte) |
| `Ctrl+L` | efface le transcript |

Les sorties d'outils longues et le bloc de réflexion sont des **blocs
pliables** : repliés par défaut au-delà de 6 lignes, un clic sur la ligne
`… N lignes — clic pour déplier` les ouvre. Une sortie tronquée affiche
`… sortie tronquée — clic pour déplier` (la troncature vient de
`maxOutputChars`, 30 000 caractères par défaut).

**Sessions** : sauvées en JSONL dans `./.harness/sessions/` (ou
`HARNESS_SESSION_DIR`). `/sessions` liste le répertoire avec taille et
aperçu du premier prompt ; `/resume <id ou préfixe>` reprend à chaud, et la
palette propose les sessions quand on tape `/resume `.

En pipe (CI, `| cat`, redirection), on retombe sur le REPL ligne a ligne ;
`--no-tui` force ce repli. Detail de la couche : `docs/12-tui.md`.

## Garde-fou I/O (protection du SSD)

Le harness compte **chaque octet écrit sur disque** (`src/harness/io.ts`) :

- `write_file` / `edit_file` avec un contenu **identique** n'écrivent rien (no-op comptabilisé) ;
- toute écriture passe par **fichier temporaire + rename** (atomique, jamais de fichier à moitié écrit) ;
- au-delà de `HARNESS_MAX_WRITES_PER_FILE_PER_TURN` écritures sur le **même fichier dans un tour**, l'outil refuse et demande un edit regroupé (frein anti-boucle infinie) ;
- un fichier réécrit `HARNESS_IO_HOT_WRITES` fois en `HARNESS_IO_HOT_WINDOW_MS` ms est signalé **hot file** (write amplification, le bug qui a usé des SSD avec Antigravity) ;
- la session JSONL est **bufferisée** : un seul `appendFile` par tour au lieu d'un par message.

`/io` affiche le compteur (total, tour courant, no-ops, hot files, top fichiers), `/ssd` lit le wear réel du disque (`smartctl` / `nvme` / `diskutil` / `Get-PhysicalDisk`). Seuils dans `.env.example` (`HARNESS_IO_WARN_MB`, `HARNESS_MAX_WRITE_MB_PER_TURN`, ...).

**Log des commandes bash** : chaque commande exécutée par l'agent est enregistrée dans la session JSONL (commande, code de sortie, durée, taille de sortie — la sortie elle-même n'est jamais persistée). `/bash` affiche l'historique (plus longues, récentes, totaux). Repris avec `--resume`, préservé par la compaction.

## Trois pièges qui font perdre des heures

**1. La fenêtre de contexte annoncée n'est pas la fenêtre utilisée.**
Ollama démarre à `num_ctx=4096` par défaut, même si le modèle sait faire 32k ou
plus. Vérifiez `ollama ps` (colonne `CONTEXT`) et gardez
`HARNESS_CONTEXT_BUDGET` **sous** cette valeur, sinon le provider renverra une
erreur de contexte que la troncature ne peut pas anticiper.

**2. Le modèle ne sait pas dans quel shell il parle.**
Sur Windows, `bash` exécute `cmd.exe` : `ls` peut être inconnu... ou très bien
exister, puisque Git for Windows l'installe dans le `PATH`. Sur macOS, ce n'est
pas l'absence qui piège mais la différence BSD/GNU (`sed -i` exige une
extension, `grep -P` n'existe pas). Deviner est donc perdu d'avance :
`src/harness/platform.ts` **sonde** une fois les commandes réellement présentes
(`where` / `command -v`), les met en cache dans `.harness/platform.json` avec
l'OS et le shell réels, et écrit le tout en tête du prompt système — plus le
gestionnaire de paquets de la machine (`brew`, `apt-get`, `dnf`, `pacman`,
`apk`, `winget`, `choco`, `scoop`). Le cache est invalidé si l'OS, le shell,
l'archi ou Node changent. Si la sonde échoue, le bloc se tait au lieu
d'affirmer un faux négatif.

**3. Un modèle qui « répond » n'est pas un modèle qui fonctionne.**
Un GGUF mal quantifié peut produire deux tokens puis s'arrêter. Si les réponses
sont absurdes, testez le provider en direct (`curl`), puis `demos/01-http-brut.ts`,
avant de suspecter le harness.

## Licence

[Apache-2.0](LICENSE) © 2026 Clément (CLVwp). Utilisation, modification et
redistribution libres, y compris commerciale, avec préservation des notices.
