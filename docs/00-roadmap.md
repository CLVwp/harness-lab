# 00 — La carte

## Ce qu'est un harness

Un modèle d'inférence est une **fonction** : `messages -> texte`.
Un harness est le programme qui transforme cette fonction en **collaborateur** :

```
utilisateur
    │
    ▼
[ prompt systeme + outils + historique ]  ← contexte
    │
    ▼
[ provider ]  ──texte/flux──►  [ rendu terminal ]
    │
    │ tool_calls ?
    ▼
[ permissions ] ──► [ exécution d'outils ] ──► [ résultats dans l'historique ]
    │                                                    │
    └──────────────── boucle ◄───────────────────────────┘
```

Tout le reste (sessions, retries, compaction, budget) existe parce que cette
boucle tourne longtemps, sur un réseau imparfait, avec une mémoire limitée.

## L'ordre d'apprentissage, et pourquoi

| Ordre | Couche | Question à laquelle elle répond |
|-------|--------|--------------------------------|
| 1 | Protocole | Que disent vraiment Ollama et OpenAI sur le fil ? |
| 2 | Normalisation | Comment ne plus jamais y penser ensuite ? |
| 3 | Outils | Comment le modèle agit-il sur des fichiers ? |
| 4 | Boucle | Quand s'arrête-t-on, et dans quel ordre écrit-on l'historique ? |
| 5 | Contexte | Que jette-t-on quand ça ne rentre plus ? |
| 6 | Robustesse | Que fait-on d'un 429, d'une coupure, d'un Ctrl+C ? |
| 7 | Sessions | Comment reprendre demain le travail d'aujourd'hui ? |
| 8 | Permissions | Comment ose-t-on laisser ça écrire sur un disque ? |
| 9 | CLI | Comment rendre tout ça utilisable à la main ? |
| 10 | TUI | Comment garder l'état sous les yeux et piloter clavier/souris ? |
| 11 | Suite | Que manque-t-il pour un outil de production ? |

Cet ordre n'est pas arbitraire : chaque couche **suppose** la précédente
vérifiée. Gérer le contexte avant de savoir streamer, c'est déboguer deux
inconnues à la fois.

## Les trois invariants à ne jamais casser

1. **Chaque `tool_call` reçoit exactement une réponse `tool`** portant le même
   `tool_call_id`, même en cas d'erreur, de refus ou de timeout. Sinon le tour
   suivant est rejeté par le provider (ou, pire, silencieusement mal interprété).
2. **L'historique est écrit avant l'action.** On enregistre le message assistant
   (avec ses `tool_calls`) *avant* d'exécuter l'outil. Ainsi un crash laisse une
   conversation réparable, pas un appel orphelin.
3. **La boucle est bornée** : un nombre d'itérations maximum, un budget de tokens,
   un timeout par outil. Sans borne, un agent qui se trompe tourne à l'infini en
   payant.

## Comment travailler ce dépôt

Pour chaque couche :

1. Lancez la démo (`npm run demo:N`) et lisez la sortie avant le code.
2. Lisez le module correspondant (ils sont courts et commentés).
3. Lisez le chapitre associé (`docs/NN-*.md`).
4. Faites un exercice de `docs/11-exercices.md` — c'est là que ça rentre.
5. Cassez volontairement quelque chose (retirez un invariant) et observez l'erreur.

## Ce que ce dépôt n'est pas

Ce n'est pas un produit : pas de MCP, pas de sous-agents, pas de sandbox noyau,
pas de checkpoints git. Ce sont des **extensions** naturelles, listées dans
`docs/10-comparaison.md`, que vous pouvez ajouter une fois les 9 couches comprises.
