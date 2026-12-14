# AGENTS.md

Conventions de ce dépôt. Il est chargé automatiquement par
`crates/harness/src/prompt.rs` et injecté dans le prompt système : c'est aussi
une démonstration de la fonctionnalité.

Le langage du dépôt est **Rust** (`crates/`). L'implémentation TypeScript
d'origine, pédagogique, est archivée sur la branche `archive/ts` (voir le
README) : ne pas la réintroduire ici.

## Règles du projet

- **Zéro dépendance inutile.** `serde`, `serde_json`, `regex`, `reqwest`
  (rustls) et `ratatui`, point. Avant d'en ajouter une, chercher dans la
  bibliothèque standard : `std::fs`, `std::process`, `std::sync::mpsc`.
- **Pas de runtime async applicatif.** `reqwest::blocking`, un thread par moteur
  et deux canaux `mpsc` par onglet. Seules les lectures déjà autorisées peuvent
  partager un lot (quatre maximum). Garder l'ordre des résultats ; une écriture
  ou une approbation coupe le lot.
- **Une dépendance se déclare dans `[workspace.dependencies]`**, jamais dans un
  crate seul : c'est ce qui rend une dérive visible en revue.
- **Commentaires en français, identifiants en anglais.** Le code est du matériel
  pédagogique : un commentaire explique une décision ou un piège, jamais ce que
  la ligne fait déjà.
- **Chaque couche reste découplée** : `core` ne connaît pas `harness`,
  `harness` ne connaît pas la TUI. Toute fuite d'un dialecte provider vers le
  haut est un bug de conception.
- **L'UI ne touche jamais l'`Agent`** : elle envoie une ligne dans le canal et
  reçoit des événements. Sinon l'approbation d'outil et l'annulation deviennent
  impossibles à raisonner.
- **Studio** : `studio.rs` orchestre les onglets et les événements. `ui.rs`
  dessine et enregistre les cibles souris. Pour une commande, synchroniser
  `COMMANDS`, la page éventuelle (`PAGES`, `PAGE_COMMANDS`), l'aide et le README.
- **Délégation** : bots en lecture seule ; sous-agents en lecture seule par
  défaut, sans outil `subagent`. Un autre mode n'est accordé que par une
  confirmation explicite de l'utilisateur dans la session parente, même en
  mode auto. Le moteur parent attend sa réponse hors du rendu. Tester succès,
  interruption, fermeture et navigation quand les indices d'onglets changent.
- **Profils** : modèles et URL par défaut dans `core::providers`. Ne jamais
  réutiliser la clé d'un autre profil, ni mettre de clé dans le transcript,
  l'historique de saisie, `workspace.json` ou les traces de débogage.
- **Persistance** : conserver la lecture des espaces existants (`serde(default)`).
  Les automatisations viennent de l'espace utilisateur, jamais d'un dépôt cloné.
  Tester les déclencheurs en TUI et sans terminal (`--tick`, `--emit`).
- **Le décodage des entrées ne s'écrit pas à la main** : crossterm livre des
  `Event` complets. Réécrire un parseur de séquences CSI est un retour en arrière.
- **Le transcript est pré-recoupé par nous** (une ligne d'écran = un index).
  C'est ce qui garantit la sélection au caractère ; ne pas déléguer le repliement
  à `Paragraph`.

## Vérifications obligatoires

```bash
cargo test --locked        # mock ou serveur local, sans clé externe
cargo clippy --locked --all-targets -- -D warnings
cargo fmt --check
```

Une modification de `agent.rs`, `context.rs`, `retry.rs` ou `session.rs` sans
test associé n'est pas terminée.

## Pièges connus de ce dépôt

- La troncature de contexte doit marquer les messages déjà tronqués, sinon boucle
  infinie (voir `crates/harness/src/context.rs`).
- `stream_with_retry` ne doit jamais rejouer un flux commencé.
- Un outil ne lève pas : il renvoie `{ content, is_error }`.
- `HARNESS_CONTEXT_BUDGET` doit rester sous `num_ctx` du provider.
- Les enums serde à tag interne n'acceptent pas les entiers 128 bits : les
  durées de session sont en `u64` (une ligne en `u128` serait ignorée en
  silence à la relecture).
- Le `delta` SSE peut manquer entièrement (chunk d'usage seul) : un chunk
  illisible est ignoré, jamais fatal.
- Toute sortie de la TUI passe par `term::restore()` : `Show`, `Clear`,
  `ResetColor`, `LeaveAlternateScreen`, et le mode brut en dernier. Oublier
  `Show` laisse le shell sans curseur ; écrire la trace de panique dans l'écran
  alternatif l'efface avec lui. `RESTORED` évite que le hook de panique et le
  `Drop` du garde restaurent deux fois — le second passage effacerait le message
  du premier.
- Après un retour de focus (`Event::FocusGained`) ou un redimensionnement, on
  appelle `terminal.clear()` : le cache de ratatui croit savoir ce qui est à
  l'écran, et c'est faux.
- Un diff de modification naît dans l'outil (`tools/diff.rs`), pas dans la TUI :
  `write_file` et `edit_file` le joignent à leur résultat, `engine.rs` le
  reconnaît à son en-tête `--- a/` et l'envoie comme un bloc. Un diff aplati en
  une ligne perd ses `+`/`-`, donc sa seule information.
- `wrap_line` garde les espaces de tête et les espaces doubles : c'est ce texte
  qui part au presse-papiers. Une indentation aplatie à l'affichage sort fausse
  du collage. Replier coupe au mot et perd le blanc du mot précédent, c'est tout.
- Un bloc replié occupe UNE ligne d'écran mais garde une entrée `starts` par
  ligne brute : sans ça le recoupage incrémental repart de travers. Et `push`
  écrit toujours dans la dernière ligne brute, donc un bloc doit se refermer sur
  une ligne vide, sinon la suite du flux atterrit dans le diff.
- Le rendu Markdown ne réécrit jamais le texte : `line_for` ne change que les
  styles, la sélection et le presse-papiers lisent `wrapped`. Une fence se suit
  par ligne brute (`Transcript::fence`, état AVANT la ligne) ; le corps d'une
  fold n'est jamais du Markdown.
