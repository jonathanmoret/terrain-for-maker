//! Opérations sur tout le terrain : relief généré, érosion et terrasses.

use crate::grid::Grid;
use crate::heightfield::Heightfield;
use crate::noise::{Noise, Random};
use glam::Vec2;
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Avancement d'un calcul lancé en arrière-plan, et demande d'arrêt.
#[derive(Default)]
pub struct Progress {
    /// Avancement, sur 1000.
    pub done: AtomicU32,
    pub cancelled: AtomicBool,
}

impl Progress {
    /// Note l'avancement. Renvoie `None` si le calcul doit s'arrêter.
    fn step(&self, part: f32) -> Option<()> {
        self.done.store((part * 1000.0) as u32, Ordering::Relaxed);
        (!self.cancelled.load(Ordering::Relaxed)).then_some(())
    }
}

// --- Relief généré --------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Landscape {
    Hills,
    Mountains,
    Island,
}

#[derive(Clone, Copy, Debug)]
pub struct Generator {
    pub landscape: Landscape,
    pub seed: u32,
    /// Hauteur entre le point bas et le point haut.
    pub height_mm: f32,
    /// Largeur des plus grandes formes.
    pub size_mm: f32,
    /// Force des petits détails, entre 0 et 1.
    pub detail: f32,
}

impl Default for Generator {
    fn default() -> Self {
        Self {
            landscape: Landscape::Mountains,
            seed: 1,
            height_mm: 30.0,
            size_mm: 90.0,
            detail: 0.5,
        }
    }
}

impl Generator {
    /// Relief complet, du point bas à zéro au point haut à `height_mm`.
    pub fn run(
        &self,
        cols: usize,
        rows: usize,
        spacing: f32,
        progress: &Progress,
    ) -> Option<Vec<f32>> {
        let noise = Noise::new(self.seed);
        // Inutile de calculer des détails plus fins que le terrain.
        let octaves = (self.size_mm / (spacing * 3.0)).log2().clamp(1.0, 10.0) as u32;
        let rough = 0.25 + 0.4 * self.detail;
        let size = Vec2::new((cols - 1) as f32, (rows - 1) as f32) * spacing;
        let height = |p: Vec2| {
            let q = p / self.size_mm;
            match self.landscape {
                Landscape::Hills => noise.fractal(q, octaves, rough),
                Landscape::Mountains => {
                    // Une déformation évite des crêtes trop régulières.
                    let warp = Vec2::new(
                        noise.fractal(q * 0.7 + 31.0, 2, 0.5),
                        noise.fractal(q * 0.7 + 57.0, 2, 0.5),
                    );
                    noise.ridged(q * 0.7 + warp * 0.25, octaves, rough)
                }
                Landscape::Island => {
                    let c = (p / size - 0.5) * 2.0;
                    let shore = 1.0 - c.length() + 0.25 * noise.fractal(q * 1.5 + 13.0, 4, 0.5);
                    let land = smoothstep(shore / 0.8);
                    land * (1.2 + noise.fractal(q, octaves, rough))
                }
            }
        };
        let mut data = vec![0.0; cols * rows];
        let batch = rows.div_ceil(50);
        for (i, lines) in data.chunks_mut(cols * batch).enumerate() {
            progress.step(0.95 * (i * batch) as f32 / rows as f32)?;
            lines
                .par_chunks_mut(cols)
                .enumerate()
                .for_each(|(k, line)| {
                    let y = i * batch + k;
                    for (x, h) in line.iter_mut().enumerate() {
                        *h = height(Vec2::new(x as f32, y as f32) * spacing);
                    }
                });
        }
        let mut grid = Grid::new(cols, rows, data);
        let (lo, hi) = grid.min_max();
        let scale = self.height_mm / (hi - lo).max(1e-6);
        grid.data
            .par_iter_mut()
            .for_each(|h| *h = (*h - lo) * scale);
        Some(grid.data)
    }
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// --- Terrasses ------------------------------------------------------------

/// Hauteur ramenée vers des paliers espacés de `step`, posés sur `base`.
/// `sharp` va de 0 (inchangé) à 1 (marches verticales).
pub fn terrace(h: f32, base: f32, step: f32, sharp: f32) -> f32 {
    let t = (h - base) / step;
    let k = t.round();
    let f = t - k; // De -0,5 à 0,5 autour du palier.
    let flat = 0.5 * sharp;
    // Plat autour du palier, puis une pente régulière jusqu'au suivant.
    let rise = ((f.abs() - flat) / (0.5 - flat).max(1e-3)).max(0.0) * 0.5;
    base + (k + rise.min(0.5) * f.signum()) * step
}

/// Taille tout le relief en terrasses à partir de son point bas.
pub fn terraces(field: &mut Heightfield, step: f32, sharp: f32) {
    let base = field.min_max().0;
    field
        .data_mut()
        .par_iter_mut()
        .for_each(|h| *h = terrace(*h, base, step, sharp));
}

// --- Érosion --------------------------------------------------------------

/// Points sur le grand côté de la grille d'érosion.
const SIDE: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErosionKind {
    /// Des gouttes creusent des ravines et déposent des alluvions.
    Rain,
    /// Les pentes trop raides s'effondrent en éboulis.
    Landslide,
}

#[derive(Clone, Copy, Debug)]
pub struct Erosion {
    pub kind: ErosionKind,
    /// Quantité, entre 0 et 1.
    pub strength: f32,
    /// Pente que l'éboulement laisse en place, en degrés.
    pub angle_deg: f32,
    pub seed: u32,
}

impl Default for Erosion {
    fn default() -> Self {
        Self {
            kind: ErosionKind::Rain,
            strength: 0.5,
            angle_deg: 40.0,
            seed: 1,
        }
    }
}

/// Ce que l'érosion ajoute et retire, sur sa grille de calcul.
pub struct Eroded(Grid);

impl Erosion {
    /// Copie du terrain, à passer à [`Self::run`].
    pub fn prepare(&self, field: &Heightfield) -> (Grid, f32) {
        let grid = match self.kind {
            ErosionKind::Rain => Grid::from_field(field, SIDE),
            // Une falaise tient en une maille : il faut toute la finesse.
            ErosionKind::Landslide => Grid::new(field.cols(), field.rows(), field.data().to_vec()),
        };
        let cell = field.width_mm() / (grid.width - 1) as f32;
        (grid, cell)
    }

    pub fn run(&self, (start, cell): (Grid, f32), progress: &Progress) -> Option<Eroded> {
        let mut grid = start.clone();
        match self.kind {
            ErosionKind::Rain => rain(&mut grid, cell, self.strength, self.seed, progress)?,
            ErosionKind::Landslide => {
                grid = landslide(grid, cell, self.angle_deg, self.strength, progress)?;
            }
        }
        for (h, before) in grid.data.iter_mut().zip(&start.data) {
            *h -= before;
        }
        Some(Eroded(grid))
    }
}

impl Eroded {
    /// Applique le résultat au terrain, sans perdre ses détails fins.
    pub fn apply(&self, field: &mut Heightfield) {
        let delta = self.0.resampled(field.cols(), field.rows());
        field
            .data_mut()
            .par_iter_mut()
            .zip(&delta.data)
            .for_each(|(h, d)| *h += d);
    }
}

/// Érosion par gouttes d'eau. Chaque goutte descend la pente, arrache de la
/// matière quand elle accélère et la dépose quand elle ralentit.
fn rain(
    grid: &mut Grid,
    cell_mm: f32,
    strength: f32,
    seed: u32,
    progress: &Progress,
) -> Option<()> {
    const LIFE: usize = 48;
    const INERTIA: f32 = 0.1;
    const CAPACITY: f32 = 5.0;
    const ERODE: f32 = 0.3;
    const DEPOSIT: f32 = 0.3;
    const EVAPORATE: f32 = 0.02;
    /// Rayon creusé par une goutte, en mailles.
    const RADIUS: isize = 3;
    /// Ramène les hauteurs, comptées en mailles, à une échelle où une goutte
    /// ne fait qu'une petite entaille.
    const UNIT: f32 = 64.0;

    let (w, h) = (grid.width, grid.height);
    if w < 4 || h < 4 {
        return Some(());
    }
    let mut dig: Vec<(isize, isize, f32)> = Vec::new();
    for y in -RADIUS..=RADIUS {
        for x in -RADIUS..=RADIUS {
            let k = 1.0 - ((x * x + y * y) as f32).sqrt() / RADIUS as f32;
            if k > 0.0 {
                dig.push((x, y, k));
            }
        }
    }
    let total: f32 = dig.iter().map(|d| d.2).sum();
    dig.iter_mut().for_each(|d| d.2 /= total);

    let scale = 1.0 / (cell_mm * UNIT);
    let map = &mut grid.data;
    map.iter_mut().for_each(|z| *z *= scale);

    let surface = |map: &[f32], p: Vec2| {
        let i = p.y as usize * w + p.x as usize;
        let f = p.fract();
        let (a, b, c, d) = (map[i], map[i + 1], map[i + w], map[i + w + 1]);
        let gradient = Vec2::new(
            (b - a) * (1.0 - f.y) + (d - c) * f.y,
            (c - a) * (1.0 - f.x) + (d - b) * f.x,
        );
        let top = a + (b - a) * f.x;
        let bottom = c + (d - c) * f.x;
        (top + (bottom - top) * f.y, gradient)
    };
    let limit = Vec2::new((w - 1) as f32, (h - 1) as f32);
    let inside = |p: Vec2| p.x >= 0.0 && p.y >= 0.0 && p.x < limit.x && p.y < limit.y;

    let mut random = Random::new(seed);
    let drops = (strength * 1.2 * (w * h) as f32) as usize;
    for n in 0..drops {
        if n % 4096 == 0 {
            progress.step(n as f32 / drops as f32)?;
        }
        let mut p = Vec2::new(random.unit(), random.unit()) * (limit - 0.01);
        let (mut dir, mut speed, mut water, mut load) = (Vec2::ZERO, 1.0f32, 1.0f32, 0.0f32);
        for _ in 0..LIFE {
            let (z, gradient) = surface(map, p);
            dir = dir * INERTIA - gradient.normalize_or_zero() * (1.0 - INERTIA);
            dir = dir.normalize_or_zero();
            let next = p + dir;
            if dir == Vec2::ZERO || !inside(next) {
                break;
            }
            let rise = surface(map, next).0 - z;
            let capacity = (-rise * speed * water * CAPACITY).max(0.0);
            let i = p.y as usize * w + p.x as usize;
            if rise > 0.0 || load > capacity {
                let amount = if rise > 0.0 {
                    rise.min(load)
                } else {
                    (load - capacity) * DEPOSIT
                };
                load -= amount;
                let f = p.fract();
                map[i] += amount * (1.0 - f.x) * (1.0 - f.y);
                map[i + 1] += amount * f.x * (1.0 - f.y);
                map[i + w] += amount * (1.0 - f.x) * f.y;
                map[i + w + 1] += amount * f.x * f.y;
            } else {
                // Jamais plus que la dénivelée : pas de trou sous la goutte.
                let amount = ((capacity - load) * ERODE).min(-rise);
                let (cx, cy) = (p.x as isize, p.y as isize);
                for &(x, y, k) in &dig {
                    let (x, y) = (cx + x, cy + y);
                    if x >= 0 && y >= 0 && x < w as isize && y < h as isize {
                        map[y as usize * w + x as usize] -= amount * k;
                        load += amount * k;
                    }
                }
            }
            speed = (speed * speed - rise * 4.0).max(0.0).sqrt();
            water *= 1.0 - EVAPORATE;
            p = next;
        }
    }
    map.iter_mut().for_each(|z| *z /= scale);
    Some(())
}

/// Fait glisser la matière là où la pente dépasse l'angle donné. Le calcul
/// part d'une grille grossière : un grand versant s'écroule ainsi en peu de
/// passes.
fn landslide(
    mut grid: Grid,
    cell_mm: f32,
    angle_deg: f32,
    strength: f32,
    progress: &Progress,
) -> Option<Grid> {
    /// Grand côté de la grille la plus grossière.
    const COARSEST: usize = 100;
    let slope = angle_deg.to_radians().tan();
    let levels = (grid.width.max(grid.height) / COARSEST).max(1).ilog2() + 1;
    // Les grandes masses bougent sur les grilles grossières. Il ne reste
    // ensuite que des arêtes locales, stables en moins de passes.
    let passes = |level: u32| {
        let full = if level < 2 && levels > 2 { 40.0 } else { 120.0 };
        (strength * full).ceil() as usize
    };
    let cost = |level: u32| passes(level) as f32 / (1u32 << (2 * level)) as f32;
    let total: f32 = (0..levels).map(cost).sum();
    let mut spent = 0.0;
    for level in (0..levels).rev() {
        let size = |n: usize| (((n - 1) >> level) + 1).max(2);
        let (w, h) = (size(grid.width), size(grid.height));
        let drop = slope * cell_mm * (grid.width - 1) as f32 / (w - 1) as f32;
        let before = if level == 0 {
            std::mem::replace(&mut grid, Grid::new(1, 1, vec![0.0]))
        } else {
            grid.resampled(w, h)
        };
        let mut now = before.clone();
        for _ in 0..passes(level) {
            progress.step(spent / total)?;
            now = slide(&now, drop);
            spent += cost(level) / passes(level) as f32;
        }
        if level == 0 {
            return Some(now);
        }
        for (n, b) in now.data.iter_mut().zip(&before.data) {
            *n -= b;
        }
        let delta = now.resampled(grid.width, grid.height);
        grid.data
            .par_iter_mut()
            .zip(&delta.data)
            .for_each(|(g, d)| *g += d);
    }
    Some(grid)
}

/// Une passe d'éboulement. `drop` est le dénivelé stable entre deux voisins.
fn slide(from: &Grid, drop: f32) -> Grid {
    let (w, h) = (from.width as isize, from.height as isize);
    let mut data = vec![0.0; from.data.len()];
    data.par_chunks_mut(from.width)
        .with_min_len(16)
        .enumerate()
        .for_each(|(y, line)| {
            for (x, out) in line.iter_mut().enumerate() {
                let here = from.data[y * from.width + x];
                let mut change = 0.0;
                for (dx, dy) in [
                    (-1isize, -1isize),
                    (0, -1),
                    (1, -1),
                    (-1, 0),
                    (1, 0),
                    (-1, 1),
                    (0, 1),
                    (1, 1),
                ] {
                    let (nx, ny) = (x as isize + dx, y as isize + dy);
                    if nx < 0 || ny < 0 || nx >= w || ny >= h {
                        continue;
                    }
                    let gap = from.data[(ny * w + nx) as usize] - here;
                    let stable = if dx * dy == 0 {
                        drop
                    } else {
                        drop * std::f32::consts::SQRT_2
                    };
                    // Ce qui sort d'un côté entre de l'autre : rien ne se perd.
                    change += (gap.abs() - stable).max(0.0) * gap.signum();
                }
                *out = here + change * 0.1;
            }
        });
    Grid::new(from.width, from.height, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generated(landscape: Landscape, seed: u32) -> Heightfield {
        let g = Generator {
            landscape,
            seed,
            ..Default::default()
        };
        let data = g.run(301, 201, 0.5, &Progress::default()).unwrap();
        Heightfield::from_data(301, 201, 0.5, data)
    }

    fn total(field: &Heightfield) -> f64 {
        field.data().iter().map(|&h| h as f64).sum()
    }

    fn steepest(field: &Heightfield) -> f32 {
        field
            .data()
            .chunks(field.cols())
            .flat_map(|l| l.windows(2).map(|p| (p[1] - p[0]).abs()))
            .fold(0.0, f32::max)
            / field.spacing()
    }

    #[test]
    fn a_generated_relief_uses_the_requested_height() {
        for l in [Landscape::Hills, Landscape::Mountains, Landscape::Island] {
            let f = generated(l, 3);
            let (lo, hi) = f.min_max();
            assert!(lo.abs() < 1e-3 && (hi - 30.0).abs() < 1e-3, "{l:?}");
            assert_eq!(f.data(), generated(l, 3).data());
            assert_ne!(f.data(), generated(l, 4).data());
        }
    }

    #[test]
    fn an_island_is_surrounded_by_flat_sea() {
        let f = generated(Landscape::Island, 5);
        for (x, y) in [(0, 0), (300, 0), (0, 200), (300, 200)] {
            assert!(f.get(x, y) < 0.5, "{}", f.get(x, y));
        }
    }

    #[test]
    fn terraces_are_flat_and_keep_the_height() {
        for h in [0.0, 0.3, 4.9, 7.2, 10.0] {
            assert!((terrace(h, 0.0, 5.0, 0.0) - h).abs() < 1e-4);
        }
        assert_eq!(terrace(5.9, 0.0, 5.0, 0.8), 5.0);
        assert_eq!(terrace(4.1, 0.0, 5.0, 0.8), 5.0);
        assert_eq!(terrace(-1.0, -3.0, 2.0, 1.0), -1.0);
        let mut previous = f32::NEG_INFINITY;
        for i in 0..1000 {
            let h = terrace(i as f32 * 0.02, 0.0, 5.0, 0.7);
            assert!(h >= previous, "{i}");
            previous = h;
        }
    }

    #[test]
    fn rain_carves_without_spikes_or_lost_matter() {
        let mut f = generated(Landscape::Mountains, 2);
        let (before, steep) = (f.clone(), steepest(&f));
        let e = Erosion::default();
        let result = e.run(e.prepare(&f), &Progress::default()).unwrap();
        result.apply(&mut f);
        f.refresh_bounds(f.full_rect());
        let (lo, hi) = f.min_max();
        assert!(lo > -3.0 && hi < 31.0, "{lo} {hi}");
        let changed = f
            .data()
            .iter()
            .zip(before.data())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(changed > 0.5, "{changed}");
        assert!(steepest(&f) < steep * 2.0, "{} {steep}", steepest(&f));
        // Un peu de matière quitte le terrain par les bords, sans plus.
        let ratio = total(&f) / total(&before);
        assert!((0.85..=1.01).contains(&ratio), "{ratio}");
    }

    #[test]
    fn a_landslide_softens_a_cliff_and_keeps_the_volume() {
        let data = (0..201 * 201)
            .map(|i| if i % 201 < 100 { 30.0 } else { 0.0 })
            .collect();
        let mut f = Heightfield::from_data(201, 201, 1.0, data);
        let before = total(&f);
        let e = Erosion {
            kind: ErosionKind::Landslide,
            strength: 1.0,
            ..Default::default()
        };
        let result = e.run(e.prepare(&f), &Progress::default()).unwrap();
        result.apply(&mut f);
        let steep = steepest(&f).atan().to_degrees();
        assert!((35.0..52.0).contains(&steep), "{steep}");
        assert!((total(&f) / before - 1.0).abs() < 0.01);
    }

    #[test]
    fn a_gentle_slope_does_not_slide() {
        let data: Vec<f32> = (0..201 * 201).map(|i| (i % 201) as f32 * 0.5).collect();
        let mut f = Heightfield::from_data(201, 201, 1.0, data.clone());
        let e = Erosion {
            kind: ErosionKind::Landslide,
            ..Default::default()
        };
        e.run(e.prepare(&f), &Progress::default())
            .unwrap()
            .apply(&mut f);
        for (a, b) in f.data().iter().zip(&data) {
            assert!((a - b).abs() < 1e-3);
        }
    }

    #[test]
    fn a_cancelled_job_stops() {
        let p = Progress::default();
        p.cancelled.store(true, Ordering::Relaxed);
        assert!(Generator::default().run(50, 50, 1.0, &p).is_none());
        let f = Heightfield::flat(100.0, 100.0, 1.0);
        let e = Erosion::default();
        assert!(e.run(e.prepare(&f), &p).is_none());
    }
}
