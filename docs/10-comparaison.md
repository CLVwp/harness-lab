# 10 — Ce qui manque pour un vrai produit

Vous avez maintenant un harness fonctionnel : boucle, outils, contexte, retries,
sessions, permissions, CLI. Voici la différence avec Vibe / Claude Code /
opencode, classée par rapport valeur/effort. C'est votre feuille de route.

## 1. MCP (Model Context Protocol) — le plus rentable

Le harness n'a pas besoin de connaître chaque intégration : il lance des serveurs
MCP et découvre leurs outils.

```
harness  <--stdio/jsonrpc-->  serveur mcp (postgres, github, figma, ...)
```

Ce qui change dans le code : `createToolRegistry` accepte des outils dont
`run()` fait un `tools/call` JSON-RPC. Le reste (schémas, permissions, boucle)
ne bouge pas — c'est le signe que la couche 3 est bien découpée.

## 2. Sous-agents et parallélisme

Un agent qui explore 40 fichiers sature son contexte. La solution des produits
mûrs : un sous-agent avec **son** contexte, qui rend une réponse courte.

```
agent principal -> spawn("trouve tous les appels a parseArgs") -> "12 occurrences dans 5 fichiers"
```

À implémenter : un outil `task(prompt)` qui crée un `createAgent` enfant avec
`history: []`, `systemPrompt` différent, et renvoie seulement `finalText`.
Piège : le budget de tokens doit être partagé, sinon les sous-agents se
multiplient sans contrôle.

## 3. Checkpoints et annulation réelle

Actuellement `--yolo` + `write_file` = pas de retour en arrière. Un produit :

- `git stash`/commit technique avant chaque tour mutateur ;
- `/undo` qui restaure l'état des fichiers ;
- une transaction par tour, pas par outil.

C'est plus important que le sandbox pour l'usage quotidien : les gens veulent
pouvoir dire « non, reviens ».

## 4. Sandbox d'exécution

Voir `docs/08-permissions.md`. Conteneur, utilisateur non privilégié, réseau
filtré, montage en lecture seule du reste du disque. Un denylist ne remplace
rien de tout ça.

## 5. Contexte plus intelligent

- **Sélection de fichiers** : aujourd'hui on donne tout ce que le modèle demande.
  Les produits injectent un index (tree-sitter, symboles, imports) et un
  retrieval borné.
- **Compaction hiérarchique** : résumer des résumés, plutôt que de re-résumer
  les segments bruts à chaque fois.
- **Cache de prompt** : Anthropic/OpenAI facturent moins un préfixe stable. Ça
  change la conception : ne pas réécrire le début de l'historique à chaque tour
  (donc compaction plutôt que suppression du plus vieux).

## 6. Qualité mesurée

Sans éval, on ne sait pas si une modification du prompt améliore ou dégrade.

- 20 tâches courtes dans un dépôt jetable (créer une fonction, corriger un test,
  renommer une variable) ;
- vérification **exécutable** (le test passe, le fichier contient X) ;
- taux de réussite + nombre d'itérations + tokens consommés.

Le job de test existe déjà ici : `node --test`. Un harness sans éval dérive.

## 7. Confort

| Manque | Effort |
|--------|--------|
| historique de saisie persistant (`~/.harness/history`) | faible |
| coloration syntaxique des diffs avant écriture | moyen |
| `AGENTS.md` par sous-dossier | faible |
| reprise après `kill -9` (transcript partiel) | déjà à moitié fait (JSONL) |
| multi-modèle dans une même session (routeur) | moyen |
| télémétrie locale (durée par outil, tokens par tour) | faible |

## 8. Ce qu'il ne faut PAS copier

- Les prompts système de 4000 mots : ils se diluent. 40 lignes suffisent.
- Les boucles de « self-correction » automatiques : elles masquent les erreurs
  au lieu de les remonter.
- Les 40 outils : chaque outil ajoute du bruit dans le prompt et une occasion de
  mauvais choix. 8 outils couvrent l'essentiel ; MCP ajoute le reste à la demande.
- La parallélisation des outils par défaut : le modèle produit un ordre, il faut
  une raison de le casser.

## Ordre suggéré pour continuer

1. `task()` (sous-agent) — 80 lignes, change tout sur les grosses tâches.
2. Checkpoint git par tour + `/undo` — 60 lignes, enlève la peur.
3. MCP stdio — 150 lignes, débloque des dizaines d'intégrations.
4. Éval de 10 tâches — l'instrument qui rend les trois précédents vérifiables.
