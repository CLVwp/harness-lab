# 03 — Les outils

```bash
npm run demo:4
```

## Un outil, c'est une description, pas du code

Le modèle ne lit jamais votre implémentation. Il reçoit :

```json
{
  "name": "edit_file",
  "description": "Remplace un extrait exact de texte dans un fichier. old_string doit apparaitre exactement une fois (sinon erreur).",
  "parameters": {
    "type": "object",
    "properties": {
      "path":       { "type": "string" },
      "old_string": { "type": "string" },
      "new_string": { "type": "string" },
      "replace_all":{ "type": "boolean" }
    },
    "required": ["path", "old_string", "new_string"]
  }
}
```

Donc **la description est l'interface**. Un outil qui échoue parce que le modèle
ne pouvait pas deviner son contrat est un bug de description, pas un bug de
modèle. Les trois phrases qui rapportent le plus :

- ce que fait l'outil, en une ligne ;
- ce qui provoque une erreur (ici : zéro ou plusieurs occurrences) ;
- ce qu'il faut faire à la place quand ça échoue (« relire le fichier »).

## Le contrat interne

```ts
export type Tool = {
  name: string;
  description: string;
  parameters: Record<string, unknown>;  // JSON Schema
  readOnly: boolean;                    // sert au preset de permissions
  run(args: Record<string, unknown>, ctx: ToolContext): Promise<ToolResult>;
};
```

`ToolResult = { content: string; isError?: boolean; meta? }`.
**Le résultat est du texte.** Pas de structure JSON renvoyée au modèle : il lit
du texte, un pointeur d'objet le fait halluciner sur le format.

## Ce qui rend un outil utilisable par un modèle

1. **Sortie bornée.** Un `grep` sans limite renvoie 50 000 lignes et détruit le
   contexte (couche 5). `maxOutputChars` + `max_results` + limite de fichiers.
2. **Erreur = texte, pas exception.** Un outil qui lève fait remonter une stack
   trace au lieu d'un message actionnable. `read_file` sur un fichier absent
   renvoie `ENOENT: ... nope.txt`, que le modèle sait exploiter.
3. **Chemins ancrés.** `resolveInside(cwd, path)` refuse `../../etc/passwd`.
   Ce n'est pas de la sécurité (couche 8), c'est de l'anti-erreur-de-bonne-foi.
4. **Idempotence quand c'est possible.** `read_file`, `glob`, `grep` peuvent être
   rejoués sans conséquence ; `write_file` et `bash` non — les permissions
   traitent ces deux familles différemment.
5. **Numéros de ligne en lecture.** Un fichier numéroté est infiniment plus
   facile à éditer pour un modèle qu'un bloc brut.

## Les huit outils

| Outil | Lecture | Rôle | Garde-fou |
|-------|---------|------|-----------|
| `read_file` | oui | contenu + numéros de ligne, `offset`/`limit` | refus > 2 Mo |
| `list_dir` | oui | arbre borné | ignore `node_modules`, `.git`, builds |
| `glob` | oui | `**/*.ts` → chemins | 2000 fichiers max, binaires exclus |
| `grep` | oui | `chemin:ligne: texte` | 60 résultats par défaut |
| `write_file` | non | fichier entier | crée les dossiers |
| `edit_file` | non | remplacement exact | unicité obligatoire |
| `delete_file` | non | suppression | fichiers seulement |
| `bash` | non | commande shell | timeout, sortie bornée |

`edit_file` mérite un mot : exiger l'unicité de `old_string` est ce qui évite le
« j'ai remplacé les 47 occurrences de `}` ». Quand c'est ambigu, l'outil refuse
et demande plus de contexte ou `replace_all: true`.

## Validation des arguments

`harness/validate.ts` implémente un sous-ensemble de JSON Schema (type,
required, enum). Trente lignes qui évitent `write_file({path: 42})`.

En amont, `harness/args.ts` **répare** le JSON des modèles : fences Markdown,
virgules finales, arguments vides. Si la réparation échoue, le message d'erreur
repart au modèle, qui corrige très bien lui-même au tour suivant. Ne jamais
crasher sur un JSON imparfait : c'est le cas normal.

## Ordre d'exécution dans un tour

Les appels d'un même tour sont exécutés **séquentiellement**. Le modèle peut
demander `write_file` puis `read_file` du même fichier ; les paralléliser casse
la causalité. On parallélise les outils *indépendants* seulement quand on sait
le prouver (lecture seule, chemins disjoints) — hors périmètre ici.

## À retenir

- La description d'outil est le contrat : soignez-la plus que le code.
- Résultat = texte borné ; erreur = texte, jamais exception.
- `read_file` numéroté + `edit_file` à match unique = la combinaison qui rend
  un agent de code réellement utilisable.
