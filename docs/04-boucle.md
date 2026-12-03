# 04 — La boucle

```bash
npm run demo:5
```

Le fichier fait ~150 lignes. C'est le cœur : tout le reste sert à le rendre
utilisable longtemps.

## Le pseudo-code, et ce qu'il cache

```
ajoute le message user
repete jusqu'a maxSteps:
    ajuste le contexte            <- couche 5
    verifie le budget             <- couche 7
    appel provider (stream)       <- couches 1-2 + retry couche 6
    enregistre le message assistant
    si pas de tool_calls: fin
    pour chaque tool_call:
        valide les args           <- couche 3
        demande la permission     <- couche 8
        execute, enregistre le message tool
```

## Invariant 1 : chaque appel reçoit une réponse

Le provider refuse (ou interprète mal) une conversation où un `tool_call` n'a
pas son `tool`. Donc **tout** chemin d'échec produit un message `tool` :

| Situation | Contenu du message `tool` |
|-----------|---------------------------|
| outil inconnu | `outil inconnu: "x". Outils disponibles: ...` |
| JSON cassé | `arguments JSON invalides: ... Renvoyer un objet JSON valide.` |
| args invalides | `arguments invalides pour read_file: champ "path": attendu string...` |
| permission refusée | `appel refuse (policy). Ne pas reessayer a l'identique.` |
| timeout / exception | `l'outil bash a echoue: timeout apres 120000 ms` |

D'où la signature interne `executeToolCall(): Promise<{message, preview, ok}>`
qui ne lève **jamais**. Sa seule tâche est de fabriquer le message de réponse.

## Invariant 2 : écrire l'historique avant d'agir

```ts
await persist({ role: 'assistant', content, toolCalls });  // AVANT
for (const call of turn.toolCalls) {
  const { message } = await executeToolCall(call, ...);     // action
  await persist(message);
}
```

Si l'outil plante, on a un assistant aux appels non répondus — réparable,
visible. Si on faisait l'inverse, on aurait des messages `tool` sans appel
parent, qui cassent la conversation au tour suivant sans trace de la cause.

## Invariant 3 : borner

- `maxSteps` (défaut 20) : un modèle qui boucle `read_file` → `grep` →
  `read_file` s'arrête avec `stopReason: 'max_steps'`.
- budget de tokens (couche 7) : vérifié **avant** chaque appel.
- timeout par outil (défaut 120 s) : `withTimeout` autour de `tool.run`.

Sans ces trois bornes, un harness est une machine à vider un compte.

## Les événements exposés au CLI

La boucle est un générateur, pas une fonction : le rendu peut afficher les
tokens au fur et à mesure et l'utilisateur peut annuler.

```ts
type AgentEvent =
  | { type: 'text'; delta } | { type: 'reasoning'; delta }
  | { type: 'tool_request'; call; args }
  | { type: 'tool_result'; name; ok; preview; ms }
  | { type: 'context'; beforeTokens; afterTokens; droppedSegments; ... }
  | { type: 'usage'; usage; budget }
  | { type: 'notice'; level; text }
  | { type: 'done'; stopReason; steps; text };
```

`stopReason` fait partie du contrat : `completed | max_steps | budget | aborted |
error`. Un harness qui ne distingue pas « fini » de « coupé » ment à son
utilisateur (et à ses tests).

## Le piège du streaming et du retry

Un flux ne se rejoue pas à moitié. `streamWithRetry` (couche 6) ne retente que si
**zéro** événement a été émis. Sinon l'utilisateur verrait deux fois le début de
la réponse, et l'historique contiendrait un texte dupliqué.

## Ce qu'on ne fait pas ici (et pourquoi)

- **Pas d'appels d'outils en parallèle** : le modèle produit des appels ordonnés
  qui peuvent dépendre les uns des autres (`write` puis `read`).
- **Pas de réessai d'outil automatique** : si `bash` échoue, c'est le modèle qui
  décide de réessayer autrement. Un harness qui réessaie à l'identique cache
  l'erreur au lieu de la corriger.
- **Pas de « correction » silencieuse** : toute anomalie devient un `notice`
  visible (`stopReason: length`, contexte au-dessus du budget...).

## À retenir

- Trois invariants : réponse à chaque appel, historique avant action, boucle
  bornée.
- Un outil ne lève jamais : il produit un message.
- La boucle expose un `stopReason` honnête.
