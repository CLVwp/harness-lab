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

## Migration Rust (`rust/`)

Le harness tourne desormais en Rust : c'est l'implementation de reference pour
l'usage (TUI ratatui, providers reels, outils, sessions, compaction). Le dossier
`src/` reste la version TypeScript pedagogique, avec ses tests, et sert de spec.

```bash
cd rust
cargo test                     # 97 tests, hors ligne, provider mock
cargo clippy --all-targets     # 0 warning attendu
cargo run -- -p "..." --no-session   # mode non interactif (mock: HARNESS_PROVIDER=mock)
```

Regles propres au Rust (mêmes intentions que les regles TS ci-dessus) :

- **Pas de runtime async** : `reqwest::blocking`, un thread pour le moteur, deux
  canaux `mpsc`. Une dependance async en tire dix.
- **Une dependance nouvelle se declare dans `[workspace.dependencies]`**, jamais
  dans un crate seul : c'est ce qui rend une derive visible en revue.
- **Le decodage des entrees ne s'ecrit pas a la main** : crossterm livre des
  `Event` complets. Reecrire un parseur de sequences CSI est un retour en arriere.
- **Le transcript est pre-recoupe par nous** (une ligne d'ecran = un index).
  C'est ce qui garantit la selection au caractere ; ne pas deleguer le repliement
  a `Paragraph`.
- **L'UI ne touche jamais l'`Agent`** : elle envoie une ligne dans le canal et
  recoit des evenements. Le jour ou l'UI mute l'agent, l'approbation d'outil et
  l'annulation deviennent impossibles a raisonner.
- Une modification de `agent.rs`, `context.rs`, `retry.rs` ou `session.rs` sans
  test associe n'est pas terminee (meme regle que cote TS).
