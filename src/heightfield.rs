//! Le relief : une grille régulière de hauteurs, en millimètres.

use glam::{Vec2, Vec3};
use rayon::prelude::*;

/// Côté d'une tuile, en échantillons. Les tuiles servent à l'historique et
/// au suivi des hauteurs extrêmes.
pub const TILE: usize = 64;

pub const MIN_SIDE_MM: f32 = 100.0;
pub const MAX_SIDE_MM: f32 = 500.0;
pub const MIN_SPACING_MM: f32 = 0.1;
pub const MAX_SPACING_MM: f32 = 2.0;

/// Rectangle d'échantillons, borne haute exclue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
}

impl Rect {
    pub fn width(&self) -> usize {
        self.x1 - self.x0
    }

    pub fn height(&self) -> usize {
        self.y1 - self.y0
    }

    pub fn overlaps(&self, other: Rect) -> bool {
        self.x0 < other.x1 && other.x0 < self.x1 && self.y0 < other.y1 && other.y0 < self.y1
    }

    pub fn union(self, other: Rect) -> Rect {
        Rect {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }
}

/// Réunit un rectangle modifié à ceux déjà accumulés.
pub fn accumulate(total: &mut Option<Rect>, rect: Option<Rect>) {
    if let Some(rect) = rect {
        *total = Some(total.map_or(rect, |t| t.union(rect)));
    }
}

#[derive(Clone, Debug)]
pub struct Heightfield {
    cols: usize,
    rows: usize,
    spacing: f32,
    data: Vec<f32>,
    /// Hauteurs minimale et maximale de chaque tuile.
    bounds: Vec<[f32; 2]>,
}

/// Nombre d'échantillons nécessaires pour couvrir une longueur.
pub fn samples_for(length_mm: f32, spacing: f32) -> usize {
    (length_mm / spacing).round() as usize + 1
}

impl Heightfield {
    /// Terrain plat, à la hauteur zéro.
    pub fn flat(width_mm: f32, depth_mm: f32, spacing: f32) -> Self {
        let cols = samples_for(width_mm, spacing);
        let rows = samples_for(depth_mm, spacing);
        Self::from_data(cols, rows, spacing, vec![0.0; cols * rows])
    }

    pub fn from_data(cols: usize, rows: usize, spacing: f32, data: Vec<f32>) -> Self {
        assert!(cols >= 2 && rows >= 2, "un terrain a au moins 2 x 2 points");
        assert_eq!(data.len(), cols * rows);
        let mut field = Self {
            cols,
            rows,
            spacing,
            data,
            bounds: vec![[0.0; 2]; cols.div_ceil(TILE) * rows.div_ceil(TILE)],
        };
        field.refresh_bounds(field.full_rect());
        field
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Distance entre deux échantillons voisins, en millimètres.
    pub fn spacing(&self) -> f32 {
        self.spacing
    }

    pub fn width_mm(&self) -> f32 {
        (self.cols - 1) as f32 * self.spacing
    }

    pub fn depth_mm(&self) -> f32 {
        (self.rows - 1) as f32 * self.spacing
    }

    pub fn data(&self) -> &[f32] {
        &self.data
    }

    /// Accès direct aux hauteurs. L'appelant doit ensuite passer la zone
    /// modifiée à [`Self::refresh_bounds`].
    pub(crate) fn data_mut(&mut self) -> &mut [f32] {
        &mut self.data
    }

    pub fn get(&self, x: usize, y: usize) -> f32 {
        self.data[y * self.cols + x]
    }

    pub fn full_rect(&self) -> Rect {
        Rect {
            x0: 0,
            y0: 0,
            x1: self.cols,
            y1: self.rows,
        }
    }

    /// Échantillons compris entre deux coins en millimètres, bords inclus.
    pub fn rect_between(&self, lo_mm: Vec2, hi_mm: Vec2) -> Option<Rect> {
        let lo = (lo_mm / self.spacing).floor().max(Vec2::ZERO);
        let hi = (hi_mm / self.spacing).ceil() + 1.0;
        let rect = Rect {
            x0: lo.x as usize,
            y0: lo.y as usize,
            x1: (hi.x.max(0.0) as usize).min(self.cols),
            y1: (hi.y.max(0.0) as usize).min(self.rows),
        };
        (rect.x0 < rect.x1 && rect.y0 < rect.y1).then_some(rect)
    }

    pub fn tile_cols(&self) -> usize {
        self.cols.div_ceil(TILE)
    }

    pub fn tile_rows(&self) -> usize {
        self.rows.div_ceil(TILE)
    }

    pub fn tile_rect(&self, tx: usize, ty: usize) -> Rect {
        Rect {
            x0: tx * TILE,
            y0: ty * TILE,
            x1: ((tx + 1) * TILE).min(self.cols),
            y1: ((ty + 1) * TILE).min(self.rows),
        }
    }

    /// Recalcule les hauteurs extrêmes des tuiles touchées par `rect`.
    pub(crate) fn refresh_bounds(&mut self, rect: Rect) {
        let (ty0, ty1) = (rect.y0 / TILE, rect.y1.div_ceil(TILE));
        let (tx0, tx1) = (rect.x0 / TILE, rect.x1.div_ceil(TILE));
        let tile_cols = self.tile_cols();
        let (cols, rows, data) = (self.cols, self.rows, &self.data);
        self.bounds[ty0 * tile_cols..ty1 * tile_cols]
            .par_chunks_mut(tile_cols)
            .enumerate()
            .for_each(|(i, line)| {
                let y0 = (ty0 + i) * TILE;
                for (tx, bound) in line.iter_mut().enumerate().take(tx1).skip(tx0) {
                    let (x0, x1) = (tx * TILE, ((tx + 1) * TILE).min(cols));
                    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
                    for y in y0..(y0 + TILE).min(rows) {
                        for &h in &data[y * cols + x0..y * cols + x1] {
                            lo = lo.min(h);
                            hi = hi.max(h);
                        }
                    }
                    *bound = [lo, hi];
                }
            });
    }

    /// Hauteurs minimale et maximale du terrain.
    pub fn min_max(&self) -> (f32, f32) {
        self.bounds
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), b| {
                (lo.min(b[0]), hi.max(b[1]))
            })
    }

    /// Hauteur interpolée en un point donné en millimètres.
    pub fn sample(&self, x_mm: f32, y_mm: f32) -> f32 {
        let fx = (x_mm / self.spacing).clamp(0.0, (self.cols - 1) as f32);
        let fy = (y_mm / self.spacing).clamp(0.0, (self.rows - 1) as f32);
        let x = (fx as usize).min(self.cols - 2);
        let y = (fy as usize).min(self.rows - 2);
        let (tx, ty) = (fx - x as f32, fy - y as f32);
        let top = self.get(x, y) * (1.0 - tx) + self.get(x + 1, y) * tx;
        let bottom = self.get(x, y + 1) * (1.0 - tx) + self.get(x + 1, y + 1) * tx;
        top * (1.0 - ty) + bottom * ty
    }

    /// Premier point du relief touché par un rayon, ou `None`.
    pub fn raycast(&self, origin: Vec3, dir: Vec3) -> Option<Vec3> {
        let dir = dir.try_normalize()?;
        let (lo, hi) = self.min_max();
        // Une petite marge évite de rater un terrain parfaitement plat.
        let min = Vec3::new(0.0, 0.0, lo - 0.01);
        let max = Vec3::new(self.width_mm(), self.depth_mm(), hi + 0.01);
        let (mut near, mut far) = (0.0_f32, f32::INFINITY);
        for axis in 0..3 {
            if dir[axis].abs() < 1e-9 {
                if origin[axis] < min[axis] || origin[axis] > max[axis] {
                    return None;
                }
                continue;
            }
            let a = (min[axis] - origin[axis]) / dir[axis];
            let b = (max[axis] - origin[axis]) / dir[axis];
            near = near.max(a.min(b));
            far = far.min(a.max(b));
        }
        if near > far {
            return None;
        }

        let above = |t: f32| {
            let p = origin + dir * t;
            p.z - self.sample(p.x, p.y)
        };
        if above(near) < 0.0 {
            // Le rayon entre par un flanc du bloc, sous la surface.
            return None;
        }
        let horizontal = dir.truncate().length() * (far - near);
        let steps = (horizontal / (self.spacing * 0.5)).ceil().max(1.0) as usize;
        let step = (far - near) / steps as f32;
        let mut previous = near;
        for i in 1..=steps {
            let t = near + step * i as f32;
            if above(t) <= 0.0 {
                let (mut a, mut b) = (previous, t);
                for _ in 0..24 {
                    let mid = 0.5 * (a + b);
                    if above(mid) > 0.0 { a = mid } else { b = mid }
                }
                let p = origin + dir * b;
                return Some(Vec3::new(p.x, p.y, self.sample(p.x, p.y)));
            }
            previous = t;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimensions_follow_the_requested_size() {
        let f = Heightfield::flat(200.0, 150.0, 0.2);
        assert_eq!((f.cols(), f.rows()), (1001, 751));
        assert!((f.width_mm() - 200.0).abs() < 1e-3);
        assert!((f.depth_mm() - 150.0).abs() < 1e-3);
    }

    #[test]
    fn bounds_track_edits() {
        let mut f = Heightfield::flat(100.0, 100.0, 1.0);
        let i = 70 * f.cols() + 90;
        f.data_mut()[i] = 12.0;
        f.refresh_bounds(Rect {
            x0: 90,
            y0: 70,
            x1: 91,
            y1: 71,
        });
        assert_eq!(f.min_max(), (0.0, 12.0));
    }

    #[test]
    fn sampling_interpolates_and_clamps() {
        let f = Heightfield::from_data(2, 2, 1.0, vec![0.0, 2.0, 4.0, 6.0]);
        assert_eq!(f.sample(0.5, 0.5), 3.0);
        assert_eq!(f.sample(-5.0, -5.0), 0.0);
        assert_eq!(f.sample(9.0, 9.0), 6.0);
    }

    #[test]
    fn raycast_hits_the_surface() {
        let (cols, rows) = (101, 101);
        let data = (0..cols * rows).map(|i| (i % cols) as f32 * 0.5).collect();
        let f = Heightfield::from_data(cols, rows, 1.0, data);
        let hit = f
            .raycast(Vec3::new(40.0, 30.0, 200.0), Vec3::NEG_Z)
            .expect("vertical");
        assert!((hit - Vec3::new(40.0, 30.0, 20.0)).length() < 1e-2);
        let hit = f
            .raycast(Vec3::new(-50.0, 50.0, 60.0), Vec3::new(1.0, 0.0, -0.5))
            .expect("oblique");
        assert!((hit.z - hit.x * 0.5).abs() < 1e-2);
        assert!((hit.x - 35.0).abs() < 1e-1, "{hit}");
        assert!(f.raycast(Vec3::new(0.0, 0.0, 200.0), Vec3::Z).is_none());
    }

    #[test]
    fn raycast_hits_a_flat_terrain() {
        let f = Heightfield::flat(100.0, 100.0, 1.0);
        let hit = f.raycast(Vec3::new(50.0, -80.0, 90.0), Vec3::new(0.0, 1.0, -0.8));
        assert!((hit.unwrap().y - 32.5).abs() < 1e-1);
    }
}
