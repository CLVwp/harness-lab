# 06 — Robustesse

```bash
npm run demo:7
```

## Classifier avant de réessayer

`core/errors.ts` transforme tout échec en `ProviderError { kind, status, retryable }`.

| kind | Exemples | Retry ? |
|------|----------|---------|
| `rate_limit` | 429 | oui |
| `server` | 500, 502, 503 | oui |
| `network` | DNS, connexion coupée, socket fermé | oui |
| `timeout` | pas d'octet reçu pendant N ms | oui |
| `auth` | 401, 403 | **non** |
| `bad_request` | 400, 404, 422 | **non** |
| `context_overflow` | « maximum context length is … » | **non** |
| `aborted` | Ctrl+C, `AbortSignal` | **non** |

Réessayer un 401 ou un dépassement de contexte à l'identique reproduit l'échec
en payant. La classification est donc la première moitié de la robustesse ;
l'absence de classification est la cause n°1 des harness qui « rament ».

`context_overflow` mérite une détection textuelle : chaque API le formule
différemment (« context length », « too many tokens », « prompt is too long »).
On cherche ces motifs dans le corps, pas seulement le code HTTP.

## Le backoff, et pourquoi le jitter

```ts
backoffDelay(attempt, base = 500, cap = 8000) = random() * min(cap, base * 2^(n-1))
```

C'est du *full jitter* : on tire uniformément entre 0 et le plafond, au lieu
d'attendre exactement la valeur. Sans jitter, cinquante clients qui prennent un
429 en même temps repartent en même temps et re-saturent le service. Observé sur
la démo : tentative 4 → 350 ms, 2673 ms, 2398 ms, 2780 ms… étalés, pas groupés.

## La limite qu'on ne peut pas ignorer

**Un flux ne se rejoue pas à moitié.**

```
scenario A : échec avant le premier événement   -> retry (rien n'est parti)
scenario B : échec après 3 tokens émis          -> abandon (sinon doublon)
```

`streamWithRetry` compte les événements déjà livrés et n'autorise le retry que
sous `maxEmittedBeforeRetry` (0 par défaut). C'est pour ça que les providers
doivent propager `signal` : annuler proprement vaut mieux que retenter sale.

## Timeouts à trois niveaux

1. **Requête provider** : `AbortSignal.timeout(120_000)` combiné au signal
   utilisateur via `AbortSignal.any([...])`.
2. **Outil** : `withTimeout(tool.run(...), 120_000)` — l'outil est peut-être une
   fonction arbitraire qui n'honore aucun signal.
3. **Commande shell** : `exec({ timeout })` + `SIGKILL`, sinon un `npm run dev`
   bloque le harness pour toujours.

Un timeout n'est pas une erreur fatale : il devient un message `tool` en erreur,
et le modèle décide de la suite.

## Annulation

Ctrl+C doit interrompre la *génération*, pas le *processus* : on garde la session,
le contexte et les fichiers déjà écrits.

```ts
const controller = new AbortController();
for await (const event of agent.send(input, { signal: controller.signal })) { ... }
// Ctrl+C -> controller.abort()
```

Le signal traverse tout : `provider.chat({ signal })` → `fetch` → `reader.read()`
rejette → `classifyFetchError` renvoie `aborted` → `done(stopReason:'aborted')`.

## Ce qui reste faux (assumé)

- Pas de retry sur les **outils** : un `bash` qui échoue est une information,
  pas un incident réseau.
- Pas de circuit breaker : sur 3 échecs consécutifs, un vrai produit couperait
  et alerterait.
- Pas de reprise de flux (`resume` d'un SSE interrompu) : peu de providers
  l'exposent, et ça demande de mettre en cache les tokens émis.

## À retenir

- Classifier (transitoire vs définitif) avant de réessayer.
- Backoff exponentiel **avec** jitter.
- Un flux commencé ne se rejoue pas.
- Timeouts à tous les niveaux, annulation qui préserve l'état.
