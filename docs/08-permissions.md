# 08 — Permissions

C'est la couche qui décide si ce projet est un jouet ou un outil.

## Trois décisions

```ts
type Decision = 'allow' | 'deny' | 'ask';
```

Presets (`createPolicy`) :

| Mode | Effet |
|------|-------|
| `read-only` | tout refusé sauf lecture (même avec approbation) |
| `default` | lecture autorisée ; `write_file`, `edit_file`, `delete_file`, `bash` demandent |
| `accept` | `write_file` / `edit_file` libres ; `bash` et `delete_file` demandent |
| `auto` | tout autorisé sauf `delete_file`, et l'escalade garde les commandes destructrices sur `ask` |

## Changer de mode à chaud

Le mode n'est pas figé au démarrage : c'est le seul réglage qu'on veut pouvoir
bouger en cours de tâche (« bon, laisse tomber les approbations pour ce
refactor »).

```ts
setMode(policy, 'auto');   // mute l'objet SUR PLACE
```

Tout le monde tient la **même référence** (`CommandContext.policy`), donc rien
n'a besoin d'être notifié : au prochain appel d'outil, `authorize` lit déjà la
nouvelle politique. Le prompt affiche le mode courant, on voit donc l'effet
immédiatement.

Deux façons de le changer :

| Point d'entrée | Exemple |
|---|---|
| flag | `--mode accept` (alias : `--yolo` = `auto`, `--read-only` = `read-only`) |
| REPL | `/mode auto`, `/mode` sans argument pour lister |

## L'escalade automatique

Une politique `allow` peut être **relevée** à `ask` par une liste de motifs :

```ts
{ test: /\bgit\s+push\b/, reason: 'git push (ecrit sur un depot distant)' }
{ test: /\brm\s+(-[a-zA-Z]*[rf][a-zA-Z]*\s+)+(\/|~|\$HOME|\*)/, reason: 'suppression recursive large' }
{ test: /\bgit\s+reset\s+--hard\b/, ... }
{ test: /\b(curl|wget)\b[^|]*\|\s*(sudo\s+)?(ba|z|da)?sh/, reason: 'script distant execute' }
```

Même en mode `auto`, une commande destructrice doit être vue par un humain.

## Le mode non interactif

`-p "..."` (comme `claude -p`) n'a personne pour répondre : `ask` devient
**`deny`**. Ce n'est pas un détail d'implémentation, c'est ce qui rend le mode
scriptable sûr. Un `-p` qui attendrait une saisie serait un `-p` qui bloque en CI.

Vérifié en réel : `-p` en mode `default` refuse `write_file` et le modèle reçoit
`appel refuse (…). Ne pas reessayer a l'identique.`

## L'approbation, dans la même boucle de lecture

Le REPL et l'approbateur partagent une **file de lignes unique**
(`src/cli/repl.ts`). Deux lecteurs sur `stdin` se volent les entrées — et en mode
pipe, les lignes non lues disparaissent silencieusement.

```
● write_file(path: z.txt)
  autoriser write_file ? (o/N) o
  ✓ ecrit z.txt (4 octets) [1 ms]
```

## Ce que ce n'est pas

**Ce n'est pas un sandbox.** `bash` exécute réellement ce qu'on lui donne ; une
commande qui ne matche aucun motif passe. Les limites réelles demandent :

- un conteneur ou une VM avec un disque monté ;
- un utilisateur système non privilégié ;
- des capacités noyau (`seccomp`, `landlock`) ;
- un réseau filtré.

Le denylist protège de l'accident et de la hate, pas d'un adversaire.

**Ce n'est pas non plus une politique par chemin.** Un vrai produit autorise
`src/**` en écriture et refuse `.env`, `~/.ssh`, `.git/hooks`. Ici, tout passe
par `resolveInside(cwd, ...)` (anti-erreur de bonne foi) + politique par outil.

## Le vrai risque d'un agent, dans l'ordre

1. **Boucle coûteuse** : `bash` lancé 40 fois parce qu'il échoue → borné par
   `maxSteps` et le budget.
2. **Écrasement silencieux** : `write_file` sur un fichier non lu → atténué par
   `edit_file` (match exact) et le prompt système (« lis avant d'écrire »).
3. **Suppression** : `delete_file` + `rm -rf` → escalade.
4. **Effet externe** : `git push`, `npm publish`, `curl | sh` → escalade.

Les 1 et 2 sont les plus fréquents de très loin. C'est pour ça que les bornes de
la couche 4 comptent plus que la liste noire.

## À retenir

- `allow` / `ask` / `deny` par outil, plus escalade sur motifs dangereux.
- Non interactif : `ask` → `deny`.
- Un denylist n'est pas un sandbox : ne pas confondre les deux promesses.
