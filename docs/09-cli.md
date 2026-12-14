# 09 — Le CLI

> L'interface interactive a deux étages : le REPL ligne à ligne décrit ici, et
> la TUI (écran alternatif, palette, souris) décrite dans `docs/12-tui.md`.
> `--no-tui` force le REPL.

```bash
npm start
```

## Deux modes, un seul agent

| Mode | Commande | Sortie |
|------|----------|--------|
| interactif | `npm start` | streaming + outils + approbations |
| non interactif | `node src/main.ts -p "..."` | réponse finale sur stdout, notices sur stderr |

Le mode `-p` écrit le texte final sur **stdout** et tout le reste sur **stderr** :
c'est ce qui permet `node src/main.ts -p "..." > patch.txt` sans polluer le
fichier avec les logs d'outils.

## Rendu du flux

`src/cli/render.ts` traduit les `AgentEvent` en lignes :

```
● read_file(path: src/calc.py)
  ✓ src/calc.py (7 lignes) 1| def add... [3 ms]
✂ contexte: 13 428 → 3 947 tokens, 1 resultat(s) tronques
  1655 tokens, 1 appel(s) | in=1568 out=87
```

Détail d'ergonomie : le renderer suit s'il est *en milieu de ligne* (`midLine`).
Sans ça, un `● tool(...)` s'affiche collé à la fin d'un texte streamé.

## Ctrl+C

Deux comportements distincts, et c'est volontaire :

- **pendant une génération** : `controller.abort()` → `stopReason: 'aborted'`,
  la session et les fichiers déjà écrits sont conservés ;
- **au repos** : fermeture du REPL.

## La file de lignes

`rl.question()` ne suffit pas dès qu'on a deux consommateurs (la boucle et
l'approbateur) ou une entrée non-TTY. D'où :

```ts
rl.on('line', line => waiter ? waiter(line) : queue.push(line));
await nextLine();   // utilisé par la boucle ET par l'approbateur
```

Symptôme évité : `/tools` puis `/context` pipés → seule la première commande
s'exécutait, les suivantes étaient émises comme événements `line` sans
listener, donc perdues.

## Slash commands

| Commande | Rôle |
|----------|------|
| `/help` | liste |
| `/tools` | outils + lecture/écriture |
| `/context` | tokens, budget, provider, session |
| `/compact` | compaction par le modèle |
| `/clear` | vide la conversation (garde le système) |
| `/exit` | quitte |

Un harness utilisable **expose ses leviers**. Sans `/context`, l'utilisateur ne
sait pas pourquoi la qualité se dégrade ; sans `/compact`, il ne peut pas
réparer.

## Configuration

`src/config.ts` : env (`.env` chargé via `process.loadEnvFile`, natif) puis flags
CLI. Les flags gagnent, et le reste du code ne lit jamais `process.env`.

```bash
HARNESS_PROVIDER=ollama HARNESS_MODEL=qwen3.5:9b-q4_K_M HARNESS_CONTEXT_BUDGET=30000 npm start
```

## À retenir

- Un agent, deux modes : interactif et `-p` (le second rend l'outil scriptable).
- stdout = réponse, stderr = instrumentation.
- Une seule file de lignes pour la boucle et les approbations.
- Les slash commands sont des leviers, pas des gadgets.
