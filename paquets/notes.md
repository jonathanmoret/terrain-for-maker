## Quel fichier choisir ?

| Ordinateur | Fichier |
| --- | --- |
| Windows 10 ou 11 | `Windows-installateur.exe`, ou `Windows-portable.exe` pour l'utiliser sans l'installer |
| Plusieurs ordinateurs Windows à équiper | `Windows.msi` |
| Mac avec une puce Apple (M1 ou plus récent) | `Mac-ARM.dmg` |
| Mac avec un processeur Intel | `Mac-Intel.dmg` |
| Ubuntu 22.04, Debian 12 ou plus récent | `Linux.deb` |
| Autre Linux | `Linux.tar.gz` |

## Première ouverture

L'application n'a pas de signature payante, donc le système demande une confirmation la première fois.

- **Windows** : dans la fenêtre bleue « Windows a protégé votre ordinateur », cliquez sur « Informations complémentaires », puis sur « Exécuter quand même ».
- **Mac** : ouvrez l'application une fois, puis allez dans Réglages Système, « Confidentialité et sécurité », et cliquez sur « Ouvrir quand même ».

## Déployer sur plusieurs ordinateurs Windows

Le paquet `.msi` installe l'application pour tous les utilisateurs. Il convient aux stratégies de groupe et à Intune. En ligne de commande, avec des droits d'administrateur :

```bat
msiexec /i TerrainForMaker-1.0.0-Windows.msi /qn
msiexec /x TerrainForMaker-1.0.0-Windows.msi /qn
```

La première commande installe sans rien afficher, la seconde désinstalle. Une version plus récente remplace l'ancienne.
