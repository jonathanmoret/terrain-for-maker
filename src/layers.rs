//! Couches à découper au laser puis à empiler, avec leurs repères de montage.

use crate::contour::{regions, without_edges};
use crate::drawing::{Drawing, Ink, Path, number_paths, number_width};
use crate::surface::Surface;
use glam::Vec2;
use rayon::prelude::*;

pub const MAX_LAYERS: usize = 400;
/// Écart maximal entre le trait et la vraie courbe.
const TOLERANCE_MM: f32 = 0.02;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// Hauteur entre deux courbes : l'épaisseur de la plaque pour empiler.
    pub step_mm: f32,
    /// Adoucit les contours.
    pub smooth_mm: f32,
    /// Largeur sous laquelle un morceau ou un trou est ignoré.
    pub smallest_mm: f32,
    /// Grave le contour de la couche suivante.
    pub outline: bool,
    /// Grave le numéro de la couche.
    pub number: bool,
    /// Diamètre des trous de centrage.
    pub holes_mm: Option<f32>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            step_mm: 3.0,
            smooth_mm: 0.5,
            smallest_mm: 3.0,
            outline: true,
            number: true,
            holes_mm: None,
        }
    }
}

/// Une plaque de la pile. La première est la base, un rectangle plein.
#[derive(Clone, Debug)]
pub struct Layer {
    pub cut: Vec<Path>,
    pub engrave: Vec<Path>,
}

/// Nombre de couches pour couvrir ce dénivelé.
pub fn layer_count(range_mm: f32, step_mm: f32) -> usize {
    ((range_mm / step_mm - 1e-3).ceil().max(1.0)) as usize
}

/// Contours assez grands de chaque couche, base comprise.
fn contours(surface: &Surface, settings: &Settings) -> Vec<Vec<Path>> {
    let (lo, hi) = surface.grid.min_max();
    let smallest = std::f32::consts::FRAC_PI_4 * settings.smallest_mm * settings.smallest_mm;
    (0..layer_count(hi - lo, settings.step_mm).min(MAX_LAYERS))
        .into_par_iter()
        .map(|k| {
            if k == 0 {
                return vec![Path::rectangle(surface.size())];
            }
            let mut paths = regions(surface, lo + k as f32 * settings.step_mm);
            paths.retain(|p| p.area().abs() >= smallest);
            paths
        })
        .collect()
}

/// Toutes les courbes superposées, sans repères.
pub fn map(surface: Surface, settings: &Settings, frame: bool) -> Drawing {
    let size = surface.size();
    let surface = surface.smoothed(settings.smooth_mm);
    let mut paths: Vec<(Ink, Path)> = contours(&surface, settings)
        .par_iter()
        .skip(1)
        .flatten()
        .flat_map(|p| without_edges(p, size))
        .map(|p| (Ink::Engrave, p.simplified(TOLERANCE_MM)))
        .collect();
    if frame {
        paths.push((Ink::Cut, Path::rectangle(size)));
    }
    Drawing { size, paths }
}

pub fn stack(surface: Surface, settings: &Settings) -> Vec<Layer> {
    let size = surface.size();
    let surface = surface.smoothed(settings.smooth_mm);
    let contours: Vec<Vec<Path>> = contours(&surface, settings)
        .into_par_iter()
        .map(|paths| paths.iter().map(|p| p.simplified(TOLERANCE_MM)).collect())
        .collect();
    let masks: Vec<Mask> = contours.par_iter().map(|c| Mask::new(c, size)).collect();
    let holes = settings
        .holes_mm
        .map(|d| (d * 0.5, centering_holes(&masks, d * 0.5 + 1.0)));

    (0..contours.len())
        .into_par_iter()
        .map(|k| {
            let mut cut = Vec::new();
            let mut engrave = Vec::new();
            let mut free = masks[k].clone();
            let above = masks.get(k + 1);
            if let Some((radius, centers)) = &holes {
                for (center, top) in centers {
                    // La couche du dessus cache toujours le trou.
                    if k < *top {
                        cut.push(Path::circle(*center, *radius));
                        free.remove_disc(*center, radius + 0.5);
                    }
                }
            }
            if settings.outline
                && let Some(next) = contours.get(k + 1)
            {
                engrave.extend(next.iter().flat_map(|p| without_edges(p, size)));
            }
            if settings.number {
                for (center, height) in number_places(&free, above, k + 1) {
                    engrave.extend(number_paths(k + 1, center, height));
                }
            }
            cut.extend(contours[k].iter().cloned());
            Layer { cut, engrave }
        })
        .collect()
}

/// Dessin d'une seule couche, à la même place sur chaque planche.
pub fn sheet(layer: &Layer, size: Vec2) -> Drawing {
    let ink = |ink: Ink, paths: &[Path]| -> Vec<(Ink, Path)> {
        paths.iter().map(|p| (ink, p.clone())).collect()
    };
    let mut paths = ink(Ink::Engrave, &layer.engrave);
    paths.extend(ink(Ink::Cut, &layer.cut));
    Drawing { size, paths }
}

/// Toutes les couches côte à côte, en rangées de la largeur de la plaque.
pub fn side_by_side(layers: &[Layer], plate_mm: f32) -> Drawing {
    const GAP_MM: f32 = 5.0;
    let boxes: Vec<(Vec2, Vec2)> = layers
        .iter()
        .map(|l| {
            l.cut
                .iter()
                .map(Path::bounds)
                .fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), (a, b)| {
                    (lo.min(a), hi.max(b))
                })
        })
        .collect();
    let mut places = Vec::new();
    let (mut at, mut row, mut width) = (Vec2::splat(GAP_MM), 0.0f32, 0.0f32);
    for (lo, hi) in &boxes {
        let size = if lo.is_finite() {
            *hi - *lo
        } else {
            Vec2::ZERO
        };
        if at.x > GAP_MM && at.x + size.x + GAP_MM > plate_mm {
            at = Vec2::new(GAP_MM, at.y + row + GAP_MM);
            row = 0.0;
        }
        places.push(at);
        at.x += size.x + GAP_MM;
        row = row.max(size.y);
        width = width.max(at.x);
    }
    let size = Vec2::new(width, at.y + row + GAP_MM);
    let mut paths = Vec::new();
    for ((layer, place), (lo, hi)) in layers.iter().zip(&places).zip(&boxes) {
        if !lo.is_finite() {
            continue;
        }
        // La première rangée est en haut de la planche.
        let by = Vec2::new(place.x, size.y - place.y - (hi.y - lo.y)) - *lo;
        for (ink, group) in [(Ink::Engrave, &layer.engrave), (Ink::Cut, &layer.cut)] {
            paths.extend(group.iter().map(|p| (ink, p.translated(by))));
        }
    }
    Drawing { size, paths }
}

/// Zone couverte par une couche, sur une grille grossière.
#[derive(Clone)]
struct Mask {
    width: usize,
    height: usize,
    cell: f32,
    inside: Vec<bool>,
}

impl Mask {
    const SIDE: f32 = 400.0;

    /// Remplit les contours, trous exclus.
    fn new(paths: &[Path], size: Vec2) -> Self {
        let cell = size.max_element() / Self::SIDE;
        let width = (size.x / cell).round() as usize;
        let height = (size.y / cell).round() as usize;
        let mut inside = vec![false; width * height];
        let mut crossings: Vec<Vec<f32>> = vec![Vec::new(); height];
        for path in paths {
            let p = &path.points;
            for i in 0..p.len() {
                let (a, b) = (p[i], p[(i + 1) % p.len()]);
                let (low, high) = if a.y < b.y { (a, b) } else { (b, a) };
                let first = (low.y / cell - 0.5).ceil().max(0.0) as usize;
                for (row, line) in crossings.iter_mut().enumerate().skip(first) {
                    let y = (row as f32 + 0.5) * cell;
                    if y >= high.y {
                        break;
                    }
                    line.push(low.x + (high.x - low.x) * (y - low.y) / (high.y - low.y));
                }
            }
        }
        for (row, line) in crossings.iter_mut().enumerate() {
            line.sort_by(f32::total_cmp);
            for pair in line.as_chunks::<2>().0 {
                let first = (pair[0] / cell - 0.5).ceil().max(0.0) as usize;
                let last = ((pair[1] / cell - 0.5).ceil().max(0.0) as usize).min(width);
                for x in first..last {
                    inside[row * width + x] = true;
                }
            }
        }
        Self {
            width,
            height,
            cell,
            inside,
        }
    }

    fn center(&self, i: usize) -> Vec2 {
        Vec2::new((i % self.width) as f32 + 0.5, (i / self.width) as f32 + 0.5) * self.cell
    }

    fn remove_disc(&mut self, center: Vec2, radius: f32) {
        for i in 0..self.inside.len() {
            if self.center(i).distance(center) < radius {
                self.inside[i] = false;
            }
        }
    }

    fn and(&self, other: &Self) -> Self {
        let mut out = self.clone();
        for (a, b) in out.inside.iter_mut().zip(&other.inside) {
            *a &= b;
        }
        out
    }

    /// Distance approchée de chaque case au bord de la zone, en mm.
    fn depths(&self) -> Vec<f32> {
        let (w, h) = (self.width, self.height);
        let mut d: Vec<f32> = self
            .inside
            .iter()
            .map(|&i| if i { f32::MAX } else { 0.0 })
            .collect();
        const DIAGONAL: f32 = std::f32::consts::SQRT_2;
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let at = |dx: isize, dy: isize| {
                    let (x, y) = (x as isize + dx, y as isize + dy);
                    if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
                        0.0
                    } else {
                        d[y as usize * w + x as usize]
                    }
                };
                let near = (at(-1, 0) + 1.0)
                    .min(at(0, -1) + 1.0)
                    .min(at(-1, -1) + DIAGONAL)
                    .min(at(1, -1) + DIAGONAL);
                d[i] = d[i].min(near);
            }
        }
        for y in (0..h).rev() {
            for x in (0..w).rev() {
                let i = y * w + x;
                let at = |dx: isize, dy: isize| {
                    let (x, y) = (x as isize + dx, y as isize + dy);
                    if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
                        0.0
                    } else {
                        d[y as usize * w + x as usize]
                    }
                };
                let near = (at(1, 0) + 1.0)
                    .min(at(0, 1) + 1.0)
                    .min(at(1, 1) + DIAGONAL)
                    .min(at(-1, 1) + DIAGONAL);
                d[i] = d[i].min(near);
            }
        }
        // Le bord passe entre deux cases.
        d.iter_mut()
            .for_each(|v| *v = (*v - 0.5).max(0.0) * self.cell);
        d
    }

    /// Morceaux séparés : la liste des cases de chacun.
    fn pieces(&self) -> Vec<Vec<usize>> {
        let (w, h) = (self.width, self.height);
        let mut left = self.inside.clone();
        let mut out = Vec::new();
        for start in 0..left.len() {
            if !std::mem::take(&mut left[start]) {
                continue;
            }
            let mut piece = vec![start];
            let mut next = 0;
            while next < piece.len() {
                let i = piece[next];
                next += 1;
                let (x, y) = (i % w, i / w);
                let mut visit = |ok: bool, j: usize| {
                    if ok && std::mem::take(&mut left[j]) {
                        piece.push(j);
                    }
                };
                visit(x > 0, i.wrapping_sub(1));
                visit(x + 1 < w, i + 1);
                visit(y > 0, i.wrapping_sub(w));
                visit(y + 1 < h, i + w);
            }
            out.push(piece);
        }
        out
    }
}

/// Place et hauteur d'un numéro sur chaque morceau. Il se cache si possible
/// sous la couche suivante.
fn number_places(mask: &Mask, above: Option<&Mask>, value: usize) -> Vec<(Vec2, f32)> {
    const SMALL_MM: f32 = 2.0;
    const LARGE_MM: f32 = 6.0;
    let depths = mask.depths();
    let hidden = above.map(|a| mask.and(a).depths());
    // Rayon du cercle qui contient un nombre de hauteur 1, soulignement compris.
    let radius = Vec2::new(number_width(value), 1.4).length() * 0.5 * 1.1;
    let best = |piece: &[usize], depths: &[f32]| {
        piece
            .iter()
            .map(|&i| (i, depths[i]))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, d)| (mask.center(i), (d / radius).min(LARGE_MM)))
            .filter(|(_, height)| *height >= SMALL_MM)
    };
    mask.pieces()
        .iter()
        .filter_map(|piece| {
            hidden
                .as_ref()
                .and_then(|h| best(piece, h))
                .or_else(|| best(piece, &depths))
        })
        .collect()
}

/// Deux trous qui traversent le plus de couches possible, avec l'indice de la
/// plus haute couche qui les contient. Une tige les relie toutes.
fn centering_holes(masks: &[Mask], margin: f32) -> Vec<(Vec2, usize)> {
    let Some(first) = masks.first() else {
        return Vec::new();
    };
    // Pour chaque case, la plus haute couche où un trou tient encore.
    let mut top = vec![0usize; first.inside.len()];
    let mut room = vec![0.0f32; first.inside.len()];
    for (k, mask) in masks.iter().enumerate() {
        for (i, d) in mask.depths().into_iter().enumerate() {
            if d >= margin && (k == 0 || top[i] == k - 1) {
                top[i] = k;
                room[i] = d;
            }
        }
    }
    let size = Vec2::new(first.width as f32, first.height as f32) * first.cell;
    let apart = size.min_element() * 0.2;
    let mut holes: Vec<(Vec2, usize)> = Vec::new();
    for _ in 0..2 {
        let best = (0..top.len())
            .filter(|&i| top[i] > 0)
            .filter(|&i| holes.iter().all(|h| h.0.distance(first.center(i)) >= apart))
            .max_by(|&a, &b| (top[a], room[a]).partial_cmp(&(top[b], room[b])).unwrap());
        if let Some(i) = best {
            holes.push((first.center(i), top[i]));
        }
    }
    holes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heightfield::Heightfield;

    /// Deux collines, de 20 et 12 mm.
    fn hills() -> Surface {
        let data = (0..401 * 301)
            .map(|i| {
                let p = Vec2::new((i % 401) as f32, (i / 401) as f32) * 0.5;
                let hill =
                    |c: Vec2, h: f32, r: f32| h * (1.0 - (p.distance(c) / r).powi(2)).max(0.0);
                hill(Vec2::new(65.0, 75.0), 20.0, 60.0) + hill(Vec2::new(160.0, 75.0), 12.0, 34.0)
            })
            .collect();
        Surface::new(&Heightfield::from_data(401, 301, 0.5, data))
    }

    fn settings() -> Settings {
        Settings {
            step_mm: 4.0,
            smooth_mm: 0.0,
            holes_mm: Some(3.0),
            ..Default::default()
        }
    }

    fn contains(layer: &Layer, p: Vec2) -> bool {
        let outlines: Vec<Path> = layer
            .cut
            .iter()
            .filter(|c| c.area() > 20.0)
            .cloned()
            .collect();
        let m = Mask::new(&outlines, Vec2::new(200.0, 150.0));
        let i = (p.y / m.cell) as usize * m.width + (p.x / m.cell) as usize;
        m.inside[i]
    }

    #[test]
    fn layers_cover_the_whole_height() {
        assert_eq!(layer_count(20.0, 4.0), 5);
        assert_eq!(layer_count(20.1, 4.0), 6);
        assert_eq!(layer_count(0.0, 4.0), 1);
        let layers = stack(hills(), &settings());
        assert_eq!(layers.len(), 5);
        // La base est pleine, puis deux morceaux, puis un seul.
        let big = |l: &Layer| l.cut.iter().filter(|p| p.area() > 20.0).count();
        assert_eq!(layers.iter().map(big).collect::<Vec<_>>(), [1, 2, 2, 1, 1]);
    }

    #[test]
    fn each_layer_carries_the_outline_of_the_next() {
        let only = Settings {
            number: false,
            holes_mm: None,
            ..settings()
        };
        let layers = stack(hills(), &only);
        for pair in layers.windows(2) {
            assert_eq!(pair[0].engrave, pair[1].cut);
        }
        assert!(layers.last().unwrap().engrave.is_empty());
    }

    #[test]
    fn holes_line_up_and_stay_hidden_under_the_next_layer() {
        let layers = stack(hills(), &settings());
        let holes = |l: &Layer| -> Vec<(Vec2, Vec2)> {
            let small = |p: &&Path| p.area() < 10.0;
            l.cut.iter().filter(small).map(Path::bounds).collect()
        };
        assert_eq!(holes(&layers[0]).len(), 2);
        for pair in layers.windows(2) {
            let below = holes(&pair[0]);
            for hole in holes(&pair[1]) {
                assert!(below.contains(&hole));
            }
            for (lo, hi) in below {
                assert!((hi.x - lo.x - 3.0).abs() < 0.02);
                assert!(contains(&pair[1], (lo + hi) * 0.5));
            }
        }
        assert!(holes(layers.last().unwrap()).is_empty());
    }

    #[test]
    fn every_piece_carries_its_number_inside_its_outline() {
        let plain = Settings {
            outline: false,
            holes_mm: None,
            ..settings()
        };
        let layers = stack(hills(), &plain);
        for (k, layer) in layers.iter().enumerate() {
            let strokes = number_paths(k + 1, Vec2::ZERO, 5.0).len();
            let pieces = layer.cut.len();
            assert_eq!(layer.engrave.len(), strokes * pieces, "couche {k}");
            for p in layer.engrave.iter().flat_map(|p| &p.points) {
                assert!(contains(layer, *p));
            }
        }
    }

    #[test]
    fn small_pieces_are_ignored() {
        let large = Settings {
            smallest_mm: 45.0,
            ..settings()
        };
        let count = |s: &Settings| {
            let paths = stack(hills(), s);
            paths.iter().map(|l| l.cut.len()).sum::<usize>()
        };
        assert!(count(&large) < count(&settings()));
    }

    #[test]
    fn side_by_side_pieces_do_not_overlap_and_fit_the_plate() {
        let layers = stack(hills(), &settings());
        let sheet = side_by_side(&layers, 420.0);
        assert!(sheet.size.x <= 420.0, "{}", sheet.size);
        let mut covered = Mask::new(&[], sheet.size);
        let mut start = 0;
        for layer in &layers {
            let cut: Vec<Path> = sheet
                .paths
                .iter()
                .filter(|p| p.0 == Ink::Cut)
                .skip(start)
                .take(layer.cut.len())
                .map(|p| p.1.clone())
                .collect();
            start += cut.len();
            for (a, b) in covered
                .inside
                .iter_mut()
                .zip(Mask::new(&cut, sheet.size).inside)
            {
                assert!(!(*a && b));
                *a |= b;
            }
        }
    }

    #[test]
    fn the_map_holds_open_curves_and_a_frame() {
        let slope = (0..101 * 101).map(|i| (i % 101) as f32 * 0.1).collect();
        let s = Surface::new(&Heightfield::from_data(101, 101, 1.0, slope));
        let d = map(
            s,
            &Settings {
                step_mm: 2.0,
                smooth_mm: 0.0,
                ..Default::default()
            },
            true,
        );
        assert!((d.length(Ink::Engrave) - 400.0).abs() < 0.5);
        assert_eq!(d.length(Ink::Cut), 400.0);
    }
}
