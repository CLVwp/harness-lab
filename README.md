# harness-lab

Un harness d'agent de code, construit **par couches**, pour comprendre ce qu'il y a
vraiment dans Vibe / Claude Code / opencode : parler à un provider d'inférence,
normaliser son flux, lui donner des outils, boucler, tenir le contexte, survivre
aux erreurs, persister, et demander la permission avant d'écrire.

Aucune dépendance npm. Node 22.18+ suffit (types TypeScript exécutés nativement).

## Démarrage immédiat (hors ligne, sans modèle)

```bash
node demos/05-boucle.ts
```

Un provider `mock` scripte un scénario : vous voyez la boucle complète
(appel → outil → résultat → nouvel appel) sans réseau. C'est aussi ce qui rend
les 108 tests reproductibles.

## Démarrage avec un vrai modèle

Avec Ollama (local, gratuit) :

```bash
ollama serve                     # si pas déjà lancé
ollama pull qwen2.5:7b           # un modèle "tools" (voir `ollama show <model>`)
cp .env.example .env             # puis adapter HARNESS_MODEL
npm start
```

Avec un endpoint compatible OpenAI (Mistral, vLLM, Groq, OpenAI, Ollama `/v1`) :

```bash
node src/main.ts \
  --provider openai \
  --base-url http://localhost:11434/v1 \
  --api-key ollama \
  --model qwen2.5:7b
```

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
    session.ts     # persistance JSONL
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

Dans le REPL : `/help`, `/tools`, `/mode`, `/context`, `/compact`, `/clear`, `/exit`.
Ctrl+C interrompt une génération sans tuer le processus.

Options utiles : `--mode <default|accept|auto|read-only>` (alias `--yolo`,
`--read-only`), `--max-steps`, `--context-budget`, `--token-budget`,
`--resume <id>`, `--no-session`, `--show-reasoning`.

La ligne de prompt tient l'etat sous les yeux, et `/mode` le change a chaud :

```
[ollama/qwen3.5:9b-q8_0 · ~2100/3200 tok · default] ›
```

## La TUI

Sur un vrai terminal, `npm start` ouvre une TUI (ecran alternatif) : transcript
defilant, palette de commandes au `/`, et une barre d'etat qui ne bouge pas.

```
●● bash(command: mkdir test)
  ✓ code de sortie: 0 [3431 ms]
  /context   etat du contexte, du budget et des permissions
  /compact   resume les vieux tours via le modele
› /co
default · ollama/qwen3.5:9b · contexte ~2100/3200 ██░░░░ · session 3f2a1c
```

| Geste | Effet |
|---|---|
| `↑` `↓` | palette si ouverte, sinon historique |
| `Tab` | complete la commande selectionnee |
| clic sur une commande | la selectionne et l'execute |
| molette, `PageUp`/`PageDown` | defile le transcript |
| `Ctrl+C` | interrompt la generation (ou quitte) |
| `Ctrl+L` | efface le transcript |

En pipe (CI, `| cat`, redirection), on retombe sur le REPL ligne a ligne ;
`--no-tui` force ce repli. Detail de la couche : `docs/12-tui.md`.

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
