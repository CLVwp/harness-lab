# 12 — La TUI

Le REPL ligne à ligne fait le travail, mais il cache l'état : où en est le
contexte, quel mode tourne, quel modèle répond, et qu'a fait l'agent trois tours
plus tôt. Un outil qu'on utilise tous les jours doit répondre à ça sans qu'on
ait à le demander.

```
┌ transcript (défilant : souris, PageUp/PageDown) ───────────────┐
│ ▸ bash(command: mkdir test)          ← nom d'outil en accent    │
│   ✓ code de sortie: 0 [3431 ms]      ← ok/err en sémantique    │
│ Le dossier est créé.                                           │
│ › /context   état du contexte, du budget et des permissions     │  ← palette
│   /compact   résume les vieux tours via le modèle               │
│ › /co                                                           │  ← saisie
└ default · ollama/qwen3.5:9b-q4_K_M · contexte ~2100/30000 ██░░░ · session 3f2a1c ┘
   ↑ barre d'état sur à-plat gris (pas de vidéo inverse), mode en accent
```

## Direction visuelle

La chrome reste quiet : fond sombre uni, neutres graphite (`ansi.ts` expose la
palette `C`), un seul accent (ambre `38;5;179`) pour le prompt `›`, les `▸`
des appels d'outils et le mode actif dans la barre d'état. La barre d'état est
un à-plat gris (`48;5;236`), pas de vidéo inverse ; la sélection dans la
palette est une `›` accent, pas un bloc inversé. Les sémantiques (ok/err/warn)
sont des 256-color atténués. Le contenu de l'agent — texte, tool calls,
résultats — porte toute la vie de l'écran.

## Trois fichiers, trois responsabilités

| Fichier | Rôle | Testable sans terminal |
|---|---|---|
| `src/cli/screen.ts` | touches + écran alternatif | non (I/O pur) |
| `src/cli/tui-model.ts` | état, réduction des touches, composition du cadre | **oui** |
| `src/cli/tui.ts` | câblage agent / commandes / approbations | oui, écran injecté |

C'est le découpage qui compte : une interface en mode brut est impossible à
déboguer à l'œil, donc tout ce qui *décide* doit vivre en fonctions pures.

## Ce que le mode brut change

`stdin.setRawMode(true)` reçoit **une touche à la fois** au lieu d'une ligne. On
gagne les flèches, la souris, l'interruption ; on perd `readline` : plus de
curseur géré, plus d'écho, plus d'historique. Il faut donc rendre la main
explicitement (`screen.close()`), sinon le shell de l'utilisateur reste cassé
après la sortie. D'où le filet `process.once('exit', restore)`.

## Ce que le terminal envoie

| Touche | Octets | Décodage |
|---|---|---|
| `↑` | `\u001B[A` | `up` |
| `PageUp` | `\u001B[5~` | `pgup` |
| clic gauche en (5,3) | `\u001B[<0;5;3M` | `click {x:5, y:3}` |
| molette haut | `\u001B[<64;x;yM` | `wheel up` |
| collage | `\u001B[200~…\u001B[201~` | `char` (bloc entier) |
| `Ctrl+C` | `\x03` | `ctrl-c` |

Deux pièges vécus : le préfixe SGR est `\u001B[<` (un `[` de plus que le CSI
habituel), et l'enveloppe de collage ressemble à une séquence de touches — il
faut la tester **avant** le décodage CSI générique, sinon `\u001B[200~` devient
« touche inconnue ».

## L'écran alternatif

`\u001B[?1049h` bascule sur un buffer dédié : la TUI ne pollue plus le scrollback
du shell, et `close()` rend l'écran précédent intact. Corollaire : on ne peut
plus « laisser défiler », il faut **adresser** chaque ligne.

```
\u001B[{row};1H{texte}\u001B[K      # une ligne, effacée jusqu'au bout
\u001B[0J                           # efface ce qui reste en dessous
```

Écrire `rows` lignes en flux ferait défiler l'écran d'une ligne à chaque
rafraîchissement ; c'est le bug classique du premier jet.

## Mesurer en colonnes visibles, pas en caractères

Une ligne colorée contient `\u001B[2m` : `length` ment, et une coupure au milieu
d'une couleur la fait fuir sur les lignes suivantes. `src/cli/ansi.ts` fournit
`visibleLength`, `truncateVisible`, `padVisible` et `wrapAnsi`, qui referment et
réaffichent les séquences autour des coupures.

ponytail assumé : un caractère large (CJK, emoji) compte pour 1 alors qu'un
terminal lui donne 2 colonnes.

## La palette

S'ouvre dès que la saisie commence par `/` **et** ne contient pas d'espace
(`/mode au` garde la saisie normale). Elle se pilote à la souris comme au
clavier :

| Geste | Effet |
|---|---|
| `↑` `↓` | change la sélection |
| `Tab` | complète la ligne |
| `Entrée` | exécute |
| clic sur une ligne | sélectionne et exécute |
| `Échap` | referme |

Le clic est résolu par calcul de ligne : au rendu, `buildFrame` renvoie
`paletteTop`, et l'événement `click` fournit `y` (1-based) → index.

## Le défilement qui ne saute pas

Le transcript est **ancré en bas**. Deux détails qui font la différence :

1. `scroll` compte les lignes remontées depuis le bas, et il est **clampé** au
   contenu réel (un `PageUp` de trop ne vide pas l'écran).
2. Si l'agent écrit pendant qu'on lit le passé, `keepViewport` incrémente
   `scroll` du nombre de lignes ajoutées : la vue ne bouge pas sous les yeux.

## Rafraîchir sans saturer

Un flux de tokens peut produire des centaines d'événements par seconde. Les
rendus sont coalescés à ~60 fps (`setTimeout(16)` sur un drapeau), et les
sorties de diagnostic de l'agent (`retry...`, qui allaient sur `stderr`)
passent par le transcript via `logTarget` — sinon elles peignent par-dessus le
cadre.

## Approbations : la même ligne de saisie

```
autoriser bash ? (o/N) ›
```

Pas de modale : la question remplace le prompt, la réponse (`o`) débloque
`approvalBridge`. Le mode non interactif garde sa règle : `ask` → `deny`.

## Quand la TUI ne s'active pas

`process.stdin.isTTY && process.stdout.isTTY` : en pipe, en CI, dans un
`node -e`, on garde le REPL ligne à ligne (`--no-tui` force ce repli). C'est
aussi ce qui rend les tests d'intégration possibles : `startTui` accepte un
`screen` factice qui capture les cadres.

## À retenir

- Mode brut = tu rends le terminal, ou tu le casses.
- Une ligne de terminal se mesure en colonnes visibles, pas en caractères.
- Tout ce qui décide est pur et testé ; seul l'I/O est sale.
- L'écran alternatif interdit le défilement naturel : on adresse et on clampe.
