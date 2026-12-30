# Terrain for Maker

Éditeur de terrain multiplateforme pour l'impression 3D, le tracé, la découpe laser et l'export de heightmap.

## Installer

Les versions publiées se trouvent dans la page [Releases](https://github.com/jonathanmoret/terrain-for-maker/releases) : un installateur, un paquet `.msi` à déployer et un programme portable pour Windows, un paquet `.deb` et une archive pour Linux, une image disque pour chaque type de Mac. [`paquets/notes.md`](paquets/notes.md) indique quel fichier choisir et comment confirmer la première ouverture.

Sous Windows et Linux, un double clic sur un projet `.terrain` l'ouvre. Sur Mac, il faut passer par le menu Fichier.

## Fonctions

Modeler un terrain de 10 à 50 cm de côté, enregistrer le projet et l'exporter pour l'impression 3D, la découpe laser et le tracé.

- Pinceaux : élever, abaisser, lisser, aplanir, bruit, terrasses et pente
- Points, droites et courbes de Bézier posés sur un plan, avec hauteur, rayon et courbe de diffusion
- Ondes qui partent d'un point, d'une droite ou d'une courbe : longueur d'onde, forme, atténuation ou amplification à chaque longueur d'onde
- Relief généré (montagnes, collines, île), érosion par la pluie et éboulement, terrasses sur tout le terrain
- Import d'une image PNG en niveaux de gris, 8 ou 16 bits
- Hauteurs minimum et maximum, mesurées depuis le sol de départ
- Interpolation de tout le relief entre deux nouvelles hauteurs, par exemple de -8 à 10 mm vers 0 à 40 mm
- Affichage en couleurs selon la hauteur, en niveaux de gris ou en couleur unie
- Annulation et rétablissement
- Fichier projet `.terrain`
- Exports STL, courbes de niveau, lignes parallèles et heightmap, avec un aperçu

## Utiliser

| Geste | Effet |
| --- | --- |
| Clic gauche | Utiliser le pinceau, ou poser et déplacer un élément |
| Clic droit et glisser | Tourner autour du terrain, ou déplacer la vue de dessus |
| Clic molette et glisser | Déplacer la vue |
| Molette | Zoomer vers la souris |
| Ctrl + molette | Changer le rayon ou la longueur d'onde |
| Maj + clic | Lisser, ou aligner une droite ou une poignée tous les 15° |
| Ctrl + clic | Inverser élever et abaisser |
| V | Passer de la vue 3D à la vue de dessus |

Sur Mac, la touche Commande remplace Ctrl.

### Tracer une courbe de Bézier

Dans l'onglet Points, choisir Courbe, puis Bosse ou creux, ou Onde.

| Geste | Effet |
| --- | --- |
| Clic | Poser un point : un angle |
| Clic et glisser | Poser un point arrondi, en tirant ses poignées |
| Clic sur le premier point | Fermer la courbe |
| Entrée, Échap ou clic sur le dernier point | Terminer la courbe |
| Glisser un point ou une poignée | Changer la forme |
| Alt + glisser une poignée | La déplacer sans l'autre |
| Glisser la courbe | La déplacer en entier |
| Double clic sur la courbe | Ajouter un point |

L'onde d'une courbe ouverte la duplique sans la déformer, dans une seule direction : à la perpendiculaire de l'axe entre son premier et son dernier point. Au-delà de ses deux bouts, la courbe continue tout droit. L'onde d'une courbe fermée s'écarte de tout son contour.

Les points, les droites, les courbes et les ondes forment une couche à part. Ils restent modifiables après des coups de pinceau, et les retirer ne touche pas au reste du relief.

## Exporter

Ctrl + E ouvre la fenêtre d'export. L'aperçu montre ce que contiendra le fichier.

| Export | Contenu |
| --- | --- |
| STL | Une pièce fermée, avec une épaisseur réglable sous le point le plus bas. Les zones plates gardent peu de triangles, et le fichier ne s'éloigne jamais du relief de plus que l'écart toléré |
| Courbes de niveau, SVG | Des couches à découper puis à empiler, dans un seul fichier ou un fichier par couche, ou une carte des courbes superposées. Repères au choix : contour de la couche suivante, numéro, deux trous de centrage |
| Lignes parallèles, SVG | Des lignes dont l'écart est constant sur la surface du relief : vues de dessus, elles se serrent dans les pentes. Un multiplicateur de 1 à 100 exagère le relief |
| Heightmap, PNG | Une image en niveaux de gris de 16 ou 8 bits |

Les fichiers SVG sont à l'échelle 1, en millimètres. Le rouge `#ff0000` se découpe, le bleu `#0000ff` se grave.

## Compiler

Il faut [Rust](https://rustup.rs) 1.95 ou plus récent.

```sh
cargo run --release
cargo test
```

Le test d'affichage dessine une image sans fenêtre. Il s'arrête sans échouer si aucune carte graphique n'est disponible ; `EXIGER_GPU=1` le rend obligatoire. `cargo run --release --example mesure` mesure les performances sur le plus grand terrain.

## Publier une version

1. Changer `version` dans `Cargo.toml`.
2. Si les dépendances ont changé, refaire `paquets/LICENCES.txt` avec la commande écrite en tête de ce fichier.
3. Pousser une étiquette du même numéro, par exemple `v1.0.0`.

GitHub Actions compile les paquets, les installe et les ouvre sur chaque système, puis les ajoute à la version qui porte cette étiquette. Si elle n'existe pas encore sur GitHub, un brouillon est créé, à relire et à publier. La variable `TERRAIN_CAPTURE` sert à ces essais : l'application enregistre une image de sa fenêtre à ce chemin, puis se ferme.

## Organisation du code

| Fichier | Rôle |
| --- | --- |
| `src/heightfield.rs` | La grille de hauteurs, en millimètres |
| `src/brush.rs` | Les pinceaux |
| `src/elements.rs` | Les points, les droites, les courbes et les ondes |
| `src/bezier.rs` | Les courbes de Bézier et la distance à une courbe |
| `src/terrain.rs` | Le terrain modifiable : couche sculptée, éléments et relief visible |
| `src/relief.rs`, `src/noise.rs` | Le relief généré, l'érosion et les terrasses |
| `src/image.rs`, `src/grid.rs` | L'import d'image et le changement de finesse |
| `src/limits.rs` | Les hauteurs limites |
| `src/history.rs` | L'annulation |
| `src/project.rs` | Le fichier projet |
| `src/stl.rs` | L'export STL et son maillage allégé |
| `src/contour.rs`, `src/layers.rs` | Les courbes de niveau, les couches et leurs repères |
| `src/hatch.rs` | Les lignes parallèles |
| `src/heightmap.rs` | L'export PNG |
| `src/drawing.rs`, `src/surface.rs` | Les tracés, le SVG et la surface à dessiner |
| `paquets/` | Les installateurs, leurs essais, l'icône et les licences |
| `src/render.rs`, `src/shader.wgsl` | L'affichage 3D |
| `src/app/` | La fenêtre |

## Licence

Terrain for Maker est distribué sous [licence MIT](LICENSE). Les licences des composants inclus se trouvent dans [`paquets/LICENCES.txt`](paquets/LICENCES.txt).
