# 02 — Normaliser : le contrat `Provider`

Objectif : que le reste du harness ne sache **jamais** qui parle.

```bash
npm run demo:3              # mock
node demos/03-provider-normalise.ts ollama
node demos/03-provider-normalise.ts openai
```

## Le contrat

`src/core/types.ts` :

```ts
export type Provider = {
  id: string;
  defaultModel: string;
  chat(req: ChatRequest): AsyncGenerator<ProviderEvent, void, void>;
  listModels?(): Promise<string[]>;
};
```

Neuf lignes. Tout le reste du dépôt ne dépend que de ça (plus `Message`,
`ToolCall`, `ToolSpec`). Concrètement : `createAgent` reçoit un `Provider`, pas
un `ProviderId`. C'est ce qui rend `demos/05-boucle.ts` exécutable sans réseau.

## Le flux normalisé

```ts
type ProviderEvent =
  | { type: 'text'; delta: string }
  | { type: 'reasoning'; delta: string }
  | { type: 'tool_call_start'; index: number; id: string; name: string }
  | { type: 'tool_call_delta'; index: number; argsDelta: string }
  | { type: 'tool_call_end'; index: number }
  | { type: 'usage'; usage: Usage }
  | { type: 'done'; stopReason: StopReason };
```

Trois décisions de conception à comprendre :

**1. Pourquoi trois événements pour un tool call ?**
Parce que c'est la réalité d'OpenAI. Si on exposait `{type:'tool_call', call}`
déjà complet, il faudrait reconstruire côté harness… dans le provider. On
préfère un seul accumulateur (`core/accumulate.ts`), testé une fois, utilisé par
tous les providers. Ollama, qui livre tout d'un bloc, émet simplement
`start`, un `delta` unique, `end`.

**2. Pourquoi `index` et pas `id` comme clé ?**
Parce que l'`id` arrive parfois après le premier delta (OpenAI) et n'existe pas
du tout (Ollama). L'index, lui, est toujours là et stable. L'id est un
identifiant pour le provider, l'index un identifiant de flux.

**3. Pourquoi `argsJson` en texte au lieu d'un objet ?**
Parce qu'on veut pouvoir *voir* et *réparer* le JSON cassé (`harness/args.ts`).
Parser dans le provider, c'est perdre l'information au pire endroit.

## `createAccumulator`

```ts
const acc = createAccumulator();
for await (const event of provider.chat(req)) acc.push(event);
const turn = acc.result();
// { content, reasoning, toolCalls, usage, stopReason }
```

Détail qui compte : `result()` force `stopReason: 'tool_calls'` dès qu'il y a au
moins un appel. Certains providers renvoient `finish_reason: "stop"` avec des
tool calls (Ollama le fait), et croire le provider ici produit une boucle qui
s'arrête après un seul appel d'outil.

## Traduire dans les deux sens

Chaque provider a deux fonctions pures, donc testables sans réseau :

- `toOllamaMessages(messages)` / `toOpenAIMessages(messages)` — historique → dialecte
- `toTools(specs)` — schéma interne → format `tools`

Points de friction réels :

| Sujet | Ollama | OpenAI-compatible |
|-------|--------|-------------------|
| Résultat d'outil | `{role:'tool', content, tool_name}` | `{role:'tool', tool_call_id, content}` |
| Lien de l'appel | par nom (fragile) | par id (strict) |
| `arguments` | objet JSON | chaîne JSON |
| Usage en streaming | dans le chunk final | seulement avec `stream_options.include_usage` |

Le lien par `tool_call_id` d'OpenAI est le comportement à imiter partout : c'est
lui qui garantit qu'un résultat ne se retrouve pas attaché au mauvais appel
quand le modèle en demande deux d'un coup.

## Vérification

```bash
node demos/03-provider-normalise.ts mock     # même code, sans réseau
node demos/03-provider-normalise.ts openai   # même code, autre dialecte
npm test                                     # l'accumulateur est couvert indirectement
```

## À retenir

- Un provider = un générateur d'événements normalisés, rien de plus.
- La normalisation des tool calls en flux se fait **une seule fois**, dans un
  accumulateur testé.
- Ce qui fuit d'un dialecte vers le haut est une dette qui se paiera dans la
  boucle, la compaction et les sessions.
