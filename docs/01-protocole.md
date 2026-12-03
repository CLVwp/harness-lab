# 01 — Le protocole, sans abstraction

Objectif : voir le fil. Une fois qu'on a lu du NDJSON et du SSE à la main, le
reste du harness devient de la plomberie évidente.

```bash
npm run demo:1   # Ollama  /api/chat      -> NDJSON
npm run demo:2   # /v1/chat/completions   -> SSE (Ollama sert aussi /v1)
```

## Les deux formats

**Ollama** : `POST /api/chat` avec `"stream": true` renvoie un objet JSON **par
ligne** (NDJSON). Le dernier porte `"done": true` et les compteurs.

```json
{"message":{"role":"assistant","content":"Bon"},"done":false}
{"message":{"role":"assistant","content":"jour"},"done":false}
{"message":{"role":"assistant","content":""},"done":true,"done_reason":"stop","prompt_eval_count":27,"eval_count":5}
```

**Compatible OpenAI** : SSE, blocs séparés par une ligne vide, chacun commençant
par `data: `, terminés par `data: [DONE]`.

```
data: {"choices":[{"delta":{"content":"Bon"}}]}
data: {"choices":[{"delta":{"content":"jour"}}]}
data: {"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":27,"completion_tokens":5}}
data: [DONE]
```

Conséquence pratique : on ne découpe **jamais** sur un paquet TCP. On accumule
dans un buffer et on cherche le séparateur (`\n` ou `\n\n`). Un paquet peut
contenir trois lignes et demie.

## Les tool calls, là où tout se joue

**Ollama** livre les appels **complets, d'un bloc, sans identifiant** :

```json
{"message":{"content":"","tool_calls":[{"function":{"name":"read_file","arguments":{"path":"src/a.ts"}}}]}}
```

Trois choses à faire côté harness :
- fabriquer un `id` (le harness en a besoin pour lier la réponse) ;
- convertir `arguments` (déjà un objet) en texte, pour avoir une
  représentation unique avec OpenAI ;
- rejouer l'appel en événements `start` / `delta` / `end`, sinon on a deux
  chemins de code différents selon le provider.

**OpenAI-compatible** livre les appels **en morceaux indexés** :

```json
{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_a","function":{"name":"read_file","arguments":"{\"pa"}}]}}]}
{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"src/a.ts\"}"}}]}}]}
```

Ici `arguments` est une **chaîne** qui se construit par concaténation, et `id`
n'arrive que sur le premier morceau. Concaténer dans le désordre donne un JSON
invalide — d'où l'accumulateur (couche 2).

## Les autres choses qu'on ne peut pas ignorer

| Champ | Pourquoi ça compte |
|-------|--------------------|
| `finish_reason` / `done_reason` | `length` signifie réponse coupée : à signaler, pas à faire passer pour un succès |
| `usage` | seule source fiable de comptage de tokens ; en streaming OpenAI, il faut `stream_options.include_usage` |
| erreurs HTTP | 429 et 5xx sont transitoires, 400/401 ne le sont pas (couche 6) |

## Piège vérifié sur cette machine

Un `HARNESS_MODEL` qui existe mais dont le GGUF est cassé produit deux tokens
puis `done: true`. Le harness ne peut pas le deviner. D'où la règle : avant de
soupçonner le harness, tester le provider en direct.

```bash
curl -s http://localhost:11434/api/chat \
  -d '{"model":"mon-modele","stream":false,"messages":[{"role":"user","content":"bonjour"}]}'
```

Si `eval_count` vaut 2 et que le texte est « Bien », le modèle est en cause.

## À retenir

- Le format du flux est une affaire de **provider**, pas de harness.
- Le buffer de découpage est la première source de bugs (jamais de split naïf).
- Tout ce que la couche 1 fait fuiter vers le haut est une dette : la couche 2
  existe pour ça.
