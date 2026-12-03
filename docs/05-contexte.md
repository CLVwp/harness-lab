# 05 — Le contexte

```bash
npm run demo:6
```

Un agent ne meurt pas de manque d'intelligence, il meurt de saturation. Cette
couche est celle qui distingue un prototype d'un outil qu'on garde ouvert toute
la journée.

## Compter les tokens sans tokenizer

`harness/tokens.ts` :

```ts
estimateTokens('...') === Math.ceil(chars / 3.6)   // + 4 par message
```

Se tromper de 15 % n'a aucune importance **si** on garde une marge
(`reserveOutput`) et **si** on corrige avec la vérité du provider :

```ts
calibrate(messages, usage.inputTokens)   // ~1.0 = estimateur correct
```

Ratio > 1.3 : sous-estimation (beaucoup de code, contenu non-ASCII).
Ratio < 0.7 : surestimation. C'est le seul moyen de savoir, sans embarquer un
tokenizer de 40 Mo par modèle.

## Les trois passes de `fitContext`

L'ordre est du moins destructeur au plus destructeur. C'est le point de
conception à retenir.

### Passe 1 — tronquer les vieux résultats d'outils

Un `grep` de 4000 tokens ne sert plus après deux tours, alors que la demande
initiale de l'utilisateur reste importante. On coupe le plus gros d'abord,
jusqu'à `toolResultCapTokens` (défaut 1500).

```
[... resultat tronque par le harness : 38 000 caracteres omis ...]
```

Détail qui a coûté un bug réel : le message tronqué garde une longueur
supérieure au plafond (à cause de la note). Sans un marqueur « déjà tronqué »,
la passe 1 le retronque indéfiniment → boucle infinie. Voir
`tests/context.test.ts`, « la troncature ne boucle pas ».

### Passe 2 — abandonner des *segments*

Un **segment** = un message `user` et tout ce qui suit jusqu'au prochain `user`.

Pourquoi pas message par message ? Parce qu'un message `tool` est orphelin sans
l'assistant qui l'a demandé : couper au milieu produit une conversation que
certaines APIs rejettent. On jette des blocs indivisibles, et on garde toujours
les `keepRecentSegments` derniers (défaut 2) : la demande en cours et sa réponse.

### Passe 3 — dernier recours, couper le texte

Si même les deux derniers segments ne rentrent pas (un collage de 200 000
caractères, un seul tour énorme), on coupe **le contenu** le plus long en deux,
sans supprimer aucun message. La structure reste valide, la conversation perd du
texte. Sans cette passe, un seul gros collage rend le harness inutilisable.

Résultat mesuré sur la démo :

| Budget | outils tronqués | segments jetés | tokens |
|--------|-----------------|----------------|--------|
| 4000 | 1 | 0 | 13 428 → 3 947 |
| 1400 | 1 | 10 | 13 428 → 1 341 |

## La compaction (passe 3 « intelligente »)

`harness/compaction.ts`. Quand la troncature détruit trop de contexte, on
remplace les vieux segments par un **résumé produit par le modèle** :

```
## Objectif / ## Fait / ## Etat actuel / ## Prochaines etapes
```

Déclenchée à la main (`/compact`) ici, parce que c'est un appel LLM
supplémentaire : on veut voir son coût avant de l'automatiser. Deux règles :

- on ne résume **jamais** le prompt système ;
- on garde les `keepRecentSegments` derniers segments bruts (sinon l'agent perd
  le fil de ce qu'il vient de faire).

## Le désaccord à connaître

`HARNESS_CONTEXT_BUDGET` doit être **inférieur** à la fenêtre réelle du
provider. Ollama démarre à `num_ctx=4096` même avec un modèle qui annonce 32k :
un budget de 24 000 sur un `num_ctx` de 4096 produit une erreur de contexte que
la troncature ne peut pas anticiper (elle croit avoir de la place).

```bash
ollama ps   # colonne CONTEXT
```

Le harness ne devine pas la fenêtre : c'est une décision d'exploitation.

## À retenir

- Estimer, puis calibrer avec `usage` : pas de tokenizer embarqué.
- Trois passes, du moins destructeur au plus destructeur.
- Segments, pas messages : jamais de `tool` orphelin.
- Le budget doit refléter la fenêtre réelle, pas la fiche technique du modèle.
