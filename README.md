# Terrain for Maker

Éditeur de terrain multiplateforme pour l'impression 3D, le tracé, la découpe laser et l'export de heightmap.

## État

Étapes 1 et 2 sur 4 : modeler un terrain de 10 à 50 cm de côté, enregistrer le projet et l'exporter en STL.

- Pinceaux : élever, abaisser, lisser, aplanir, bruit, terrasses et pente
- Points et droites posés sur un plan, avec hauteur, rayon et courbe de diffusion
- Ondes qui partent d'un point ou d'une droite : longueur d'onde, forme, atténuation ou amplification avec la distance
- Relief généré (montagnes, collines, île), érosion par la pluie et éboulement, terrasses sur tout le terrain
- Import d'une image PNG en niveaux de gris, 8 ou 16 bits
- Hauteurs minimum et maximum, mesurées depuis le sol de départ, et étirement du relief entre les deux
- Annulation et rétablissement
- Fichier projet `.terrain`
- Export STL fermé, avec une épaisseur réglable sous le point le plus bas

## Utiliser

| Geste | Effet |
| --- | --- |
| Clic gauche | Utiliser le pinceau, ou poser et déplacer un élément |
| Clic droit et glisser | Tourner autour du terrain, ou déplacer la vue de dessus |
| Clic molette et glisser | Déplacer la vue |
| Molette | Zoomer vers la souris |
| Ctrl + molette | Changer le rayon ou la longueur d'onde |
| Maj + clic | Lisser, ou aligner une droite tous les 15° |
| Ctrl + clic | Inverser élever et abaisser |
| V | Passer de la vue 3D à la vue de dessus |

Sur Mac, la touche Commande remplace Ctrl.

Les points, les droites et les ondes forment une couche à part. Ils restent modifiables après des coups de pinceau, et les retirer ne touche pas au reste du relief.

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
| `src/elements.rs` | Les points, les droites et les ondes |
| `src/terrain.rs` | Le terrain modifiable : couche sculptée, éléments et relief visible |
| `src/relief.rs`, `src/noise.rs` | Le relief généré, l'érosion et les terrasses |
| `src/image.rs`, `src/grid.rs` | L'import d'image et le changement de finesse |
| `src/limits.rs` | Les hauteurs limites |
| `src/history.rs` | L'annulation |
| `src/project.rs` | Le fichier projet |
| `src/stl.rs` | L'export STL |
| `src/render.rs`, `src/shader.wgsl` | L'affichage 3D |
| `src/app/` | La fenêtre |
