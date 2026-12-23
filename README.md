# Terrain for Maker

Éditeur de terrain multiplateforme pour l'impression 3D, le tracé, la découpe laser et l'export de heightmap.

## État

Étape 1 sur 4 : modeler un terrain de 10 à 50 cm de côté, enregistrer le projet et l'exporter en STL.

- Pinceaux : élever, abaisser, lisser, aplanir, avec rayon, force, bord et forme réglables
- Hauteurs minimum et maximum, mesurées depuis le sol de départ, que les pinceaux ne dépassent pas
- Étirement du relief entre ces deux hauteurs
- Annulation et rétablissement
- Fichier projet `.terrain`
- Export STL fermé, avec une épaisseur réglable sous le point le plus bas

## Utiliser

| Geste | Effet |
| --- | --- |
| Clic gauche | Utiliser le pinceau |
| Clic droit et glisser | Tourner autour du terrain |
| Clic molette et glisser | Déplacer la vue |
| Molette | Zoomer vers la souris |
| Ctrl + molette | Changer le rayon du pinceau |
| Maj + clic | Lisser |
| Ctrl + clic | Inverser élever et abaisser |

Sur Mac, la touche Commande remplace Ctrl.

## Compiler

Il faut [Rust](https://rustup.rs) 1.95 ou plus récent.

```sh
cargo run --release
cargo test
```

Le test d'affichage dessine une image sans fenêtre. Il s'arrête sans échouer si aucune carte graphique n'est disponible ; `EXIGER_GPU=1` le rend obligatoire. `cargo run --release --example mesure` mesure les performances sur le plus grand terrain.

## Organisation du code

| Fichier | Rôle |
| --- | --- |
| `src/heightfield.rs` | La grille de hauteurs, en millimètres |
| `src/brush.rs` | Les pinceaux |
| `src/limits.rs` | Les hauteurs limites et l'étirement du relief |
| `src/history.rs` | L'annulation |
| `src/project.rs` | Le fichier projet |
| `src/stl.rs` | L'export STL |
| `src/render.rs`, `src/shader.wgsl` | L'affichage 3D |
| `src/app.rs` | La fenêtre |
