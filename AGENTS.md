# AGENTS.md

Conventions de ce dépôt. Il est chargé automatiquement par
`src/harness/prompt.ts` et injecté dans le prompt système : c'est aussi une
démonstration de la fonctionnalité.

## Règles du projet

- **Zéro dépendance npm.** Node 22.18+ exécute les `.ts` nativement (type
  stripping). Ne pas ajouter de `package.json` de dépendances : si un besoin
  semble l'exiger, chercher dans `node:util`, `node:fs`, `node:crypto`.
- **Syntaxe effaçable uniquement** : pas d'`enum`, pas de `namespace`, pas de
  propriétés de constructeur, pas de décorateurs. Les types seuls s'écrivent
  avec `import type`.
- **Commentaires en français, identifiants en anglais.** Le code est du matériel
  pédagogique : un commentaire explique une décision ou un piège, jamais ce que
  la ligne fait déjà.
- **Chaque couche reste découplée** : `core/` ne connaît pas `harness/`,
  `harness/` ne connaît pas `cli/`. Toute fuite d'un dialecte provider vers le
  haut est un bug de conception.

## Vérifications obligatoires

```bash
npm test          # 108 tests, hors ligne, provider mock
npm run demo:5    # la boucle sans réseau
```

Une modification de `context.ts`, `agent.ts`, `retry.ts` ou `session.ts` sans
test associé n'est pas terminée.

## Pièges connus de ce dépôt

- La troncature de contexte doit marquer les messages déjà tronqués, sinon boucle
  infinie (voir `tests/context.test.ts`).
- `streamWithRetry` ne doit jamais rejouer un flux commencé.
- Un outil ne lève pas : il renvoie `{ content, isError }`.
- `HARNESS_CONTEXT_BUDGET` doit rester sous `num_ctx` du provider.
