# 11 — Exercices

Un exercice par couche. Chacun se fait **en cassant** quelque chose ou en
ajoutant une petite pièce, puis en vérifiant avec `npm test` ou une démo.
Les tests existants sont là pour vous dire si vous avez cassé un invariant.

## Couche 1 — protocole

1. Dans `demos/01-http-brut.ts`, ajoutez `num_ctx: 512` dans `options` et envoyez
   un message de 2000 mots. Observez l'erreur exacte d'Ollama, puis sa classe
   (`context_overflow`).
2. Faites un provider « faux flux » : un `ReadableStream` qui produit les lignes
   d'un NDJSON en paquets de 3 octets. Vérifiez que votre parseur survit.
   *(Indice : c'est le scénario qui casse un `split('\n')` naïf.)*

## Couche 2 — normalisation

3. Ajoutez un provider `anthropic` (ou un deuxième compatible OpenAI) dans
   `src/core/providers/`. Contrainte : **aucune** modification ailleurs dans
   `src/`. Si vous devez toucher `agent.ts`, c'est que le contrat fuit — notez où.
4. Écrivez un test de l'accumulateur avec un flux où l'`id` du tool call arrive
   au deuxième delta. Vérifiez que `result().toolCalls[0].id` est le bon.

## Couche 3 — outils

5. Ajoutez `todo_write` (une liste de tâches en mémoire, visible par le modèle).
   Deux questions de conception : où vit l'état, et comment il survit à une
   session reprise ?
6. Rendez `grep` **parallèle** (4 fichiers à la fois) sans casser le bornage.
   Mesurez sur un dépôt réel : le gain est-il supérieur au bruit ?
7. Provoquez un `edit_file` ambigu (mot répété 3 fois) et lisez le message
   d'erreur que reçoit le modèle. Réécrivez-le pour qu'il soit *actionnable*.

## Couche 4 — boucle

8. Retirez `yield` sur `tool_result` et regardez ce qui se passe. Puis retirez
   l'écriture de l'assistant *avant* exécution : quel message d'erreur obtient-on
   au tour suivant ? (C'est l'invariant 2.)
9. Ajoutez `stopReason: 'stuck'` : si trois tours consécutifs appellent le même
   outil avec les mêmes arguments, on arrête. Écrivez le test.

## Couche 5 — contexte

10. Réglez `HARNESS_CONTEXT_BUDGET` volontairement trop haut pour votre modèle
    (`ollama ps` → CONTEXT). Observez l'erreur, puis corrigez : la couche 5 doit
    pouvoir s'auto-limiter en lisant `context_overflow`.
11. Rendez la passe 3 plus intelligente : au lieu de couper en deux, garder le
    début et la fin (les imports et les exports comptent plus que le milieu).
12. Automatisez `/compact` : déclencher la compaction quand `plan.overBudget`
    survient deux tours de suite.

## Couche 6 — robustesse

13. Faites renvoyer un 429 par un faux serveur HTTP local (`node:http`), puis
    vérifiez que le retry fonctionne et que le message affiché indique le délai.
14. Ajoutez un `circuit breaker` : après 3 échecs consécutifs, refuser d'appeler
    pendant 60 s avec un message clair.

## Couche 7 — sessions

15. Implémentez `--list-sessions` dans le CLI (5 lignes avec `SessionStore.list`).
16. Rendez `SessionStore.open` tolérant à un changement de modèle : enregistrez
    le modèle dans chaque message assistant et signalez un mélange dans `/context`.

## Couche 8 — permissions

17. Ajoutez une politique par chemin : autoriser `src/**`, demander pour le
    reste, refuser `.env`, `**/*.key`, `.git/**`. Où placer cette logique pour
    que les outils n'aient pas à la connaître ?
18. Faites en sorte que « o » mémorise l'autorisation pour **cet outil et ce
    chemin** jusqu'à la fin de la session (comme les produits mûrs).

## Couche 9 — CLI

19. Ajoutez un diff coloré avant l'exécution de `edit_file` dans l'approbation.
    C'est l'amélioration d'UX qui rapporte le plus.
20. Rendez `-p` utilisable en pipe : `echo "explique ce fichier" | node src/main.ts -p -`.

## Couche 10 — la TUI

21. Ajoutez le cycle de mode au clavier (`Shift+Tab` parcourt default → accept →
    auto → read-only). Il faut lire les keypress bruts, pas les lignes : c'est
    l'exercice qui fait comprendre pourquoi un TUI n'utilise pas `readline`.
22. Affichez dans la palette les commandes **récemment utilisées** en tête de
    liste. Mesurez : est-ce que ça change vraiment votre façon de taper ?
23. Rendez le transcript sélectionnable : clic + glisser copie le texte d'une
    ligne (indice : il faut sortir du mode brut le temps de la sélection).
24. Faites survivre la TUI à un `SIGWINCH` pendant une génération, puis à un
    `Ctrl+Z`. Vous allez découvrir tout ce que `readline` faisait pour vous.

## Couche 11 — la suite

25. Implémentez un outil `task(prompt)` : sous-agent avec contexte vide et budget
    partagé. Mesurez sur une tâche d'exploration de 20 fichiers : tokens
    consommés avec et sans.
26. Écrivez 10 tâches d'éval exécutables et un `npm run eval` qui affiche taux de
    réussite, itérations moyennes et tokens totaux.

## Le test qui vaut tout le reste

Écrivez une éval de **5 tâches** sur un dépôt jetable :

```bash
# tâche 1 : "ajoute une fonction mul dans src/calc.py et vérifie"
# vérification : grep -q 'def mul' src/calc.py
```

Lancez-la avec deux prompts système différents, deux modèles, deux budgets de
contexte. Vous ne pourrez plus vous passer de la mesure — et vous saurez
pourquoi chaque couche existe.
