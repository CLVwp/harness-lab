# 07 — Sessions et budget

```bash
npm run demo:8
```

## JSONL append-only

Un fichier par session, un événement par ligne :

```
{"t":"meta","id":"20261203-213604-4frs","createdAt":"...","cwd":"...","provider":"ollama","model":"..."}
{"t":"message","m":{"role":"user","content":"Combien de fonctions ?"}}
{"t":"message","m":{"role":"assistant","content":"","toolCalls":[{"id":"ollama_call_0","name":"read_file","argsJson":"{\"path\":\"src/calc.py\"}"}]}}
{"t":"message","m":{"role":"tool","toolCallId":"ollama_call_0","name":"read_file","content":"src/calc.py (7 lignes)..."}}
{"t":"message","m":{"role":"assistant","content":"Il y a 2 fonctions : add et mul."}}
{"t":"usage","input":1570,"output":60}
{"t":"note","text":"reprise prevue"}
```

Pourquoi append-only :

- **robuste au crash** : relire suffit ; la dernière ligne incomplète est ignorée
  (`tests/session.test.ts` le vérifie) ;
- **diff-able** : on peut ouvre deux sessions dans un éditeur ;
- **rejouable** : le transcript est la source de vérité, pas un état en mémoire.

## Ce qu'on ne stocke pas

Le **prompt système**. Il est reconstruit à chaque démarrage depuis
`harness/prompt.ts` + `AGENTS.md` du dépôt + l'environnement détecté.

Conséquence : améliorer le prompt n'invalide pas les anciennes sessions. C'est
un choix explicite, et il faut le connaître avant d'écrire un prompt qui contient
des données propres à une session.

## L'environnement, détecté une fois et mis en cache

Un modèle qui ne sait pas dans quel shell il parle écrit `ls` sur Windows,
lit « commande inconnue », puis improvise : trois tours perdus pour une
information que le harness avait sous la main.

`src/harness/platform.ts` produit donc un bloc `## Environnement` (OS, shell
réellement utilisé par `bash`, **commandes réellement trouvées dans le `PATH`**,
builtins du shell, Node, cwd) injecté en tête du prompt système. Il n'est jamais
tronqué ni compacté : la boucle et la compaction ne touchent qu'aux messages qui
suivent.

Pourquoi sonder au lieu d'affirmer : sur Windows, `ls` n'existe pas... sauf que
Git for Windows l'installe dans le `PATH`. Une phrase codée en dur serait donc
fausse sur la moitié des machines. `where ls cat grep ...` (ou `command -v`)
répond en une invocation, et si la sonde échoue on ne dit rien : un faux
négatif coûte plus cher que le silence.

Ce qui coûte un processus est mis en cache : `.harness/platform.json` est relu
tel quel tant que l'OS, le shell, l'archi, Node et le cwd n'ont pas changé. Poser
`HARNESS_SHELL=bash` plus tard invalide le cache — sinon on continuerait à
décrire un shell qui n'est plus utilisé. La sonde prend ~0,6 s une fois par
projet (Windows, 17 motifs) puis 0 s.

### Trois systèmes, trois pièges (pas trois versions du même)

| OS | Ce qui coûte des tours | Ce que le bloc ajoute |
|---|---|---|
| Windows | `ls` absent... ou présent via Git ; `dir`/`type` sont des builtins | builtins cmd + gestionnaire de paquets (`winget`, `choco`, `scoop`) |
| macOS | BSD et non GNU : `sed -i` exige une extension, `grep -P` absent, `xargs` sans `-r` | rappel BSD + `brew install` |
| Linux | `python` souvent absent alors que `python3` est là ; paquets selon la distribution | rappel GNU + `apt-get`/`dnf`/`pacman`/`apk` réellement trouvé |

On ne sonde que ce qui existe sur la machine (`probedFor(osKind)`) : annoncer
« brew absent » sur Windows serait du bruit payé à chaque tour.

Vérifié en réel sous WSL2 (Linux, 6.6.87) pour la branche POSIX
(`ls cat grep rm which find wc sed npm apk`) ; macOS est couvert par les tests
avec un jeu de commandes injecté, faute de machine sous la main.

```bash
cat .harness/platform.json   # ce que le modèle a lu au démarrage
```

## Reprendre (`--resume`)

```bash
node src/main.ts --resume 20261203-213604-4frs
```

```ts
session = await SessionStore.open(dir, id);
history = session.messages;          // rejeu du JSONL
agent = createAgent({ history, session, ... });
```

Vérifié en réel : le second tour répond sans relire le fichier, parce que le
contenu est déjà dans l'historique rejoué.

## La seule réécriture : la compaction

Après `compact()`, le transcript est réécrit (fichier temporaire puis `rename`,
donc atomique). `rewrite()` conserve l'identité de session et le cumul d'usage :

```
system + "resume de la conversation" + 2 derniers segments
```

## Budget de tokens

`harness/budget.ts`. Trois usages différents, à ne pas confondre :

| Plafond | Où | Effet |
|---------|-----|-------|
| `contextBudget` | avant chaque appel | troncature (couche 5) |
| `tokenBudget` | avant chaque appel | `stopReason: 'budget'`, arrêt net |
| `maxSteps` | chaque itération | `stopReason: 'max_steps'` |

Un budget non fourni est **non borné** (`Infinity`), pas zéro : `TokenBudget()`
ne bloque jamais. C'est volontaire — un budget par défaut trop bas coupe des
sessions légitimes, et l'utilisateur ne comprend pas d'où vient l'arrêt.

```bash
node src/main.ts --token-budget 200000
```

Note : si le provider n'envoie pas `usage`, `spent` reste à 0. Le budget ne
protège alors que par `maxSteps`. Un harness sérieux compte aussi lui-même
(couche 5) pour ne pas dépendre de cette remontée.

## À retenir

- JSONL append-only : robuste, diff-able, rejouable.
- Le prompt système se reconstruit, il ne se stocke pas.
- Compaction = la seule réécriture, via rename atomique.
- Trois plafonds distincts, trois effets distincts.
