//! Copie du relief à la finesse utile pour un dessin.

use crate::grid::Grid;
use crate::heightfield::Heightfield;
use glam::Vec2;

/// Au-delà, les détails sont plus fins que le trait d'une machine.
const MAX_SIDE: usize = 2501;

#[derive(Clone, Debug)]
pub struct Surface {
    pub grid: Grid,
    /// Écart entre deux points sur chaque axe, en mm.
    pub step: Vec2,
}

impl Surface {
    pub fn new(field: &Heightfield) -> Self {
        let grid = if field.cols().max(field.rows()) > MAX_SIDE {
            Grid::from_field(field, MAX_SIDE)
        } else {
            Grid::new(field.cols(), field.rows(), field.data().to_vec())
        };
        let cells = Vec2::new((grid.width - 1) as f32, (grid.height - 1) as f32);
        let step = Vec2::new(field.width_mm(), field.depth_mm()) / cells;
        Self { grid, step }
    }

    pub fn size(&self) -> Vec2 {
        Vec2::new((self.grid.width - 1) as f32, (self.grid.height - 1) as f32) * self.step
    }

    /// Adoucit les détails plus petits que `radius_mm`.
    pub fn smoothed(self, radius_mm: f32) -> Self {
        Self {
            // Trois passes de flou étalent environ sur le double du rayon.
            grid: self.grid.blurred(radius_mm / self.step.x * 0.5),
            step: self.step,
        }
    }

    pub fn at(&self, p: Vec2) -> f32 {
        sample(&self.grid, p / self.step)
    }
}

/// Hauteur entre les points d'une grille, position donnée en points.
pub fn sample(grid: &Grid, p: Vec2) -> f32 {
    let (w, h) = (grid.width, grid.height);
    let p = p.clamp(Vec2::ZERO, Vec2::new((w - 1) as f32, (h - 1) as f32));
    let (x, y) = ((p.x as usize).min(w - 2), (p.y as usize).min(h - 2));
    let t = p - Vec2::new(x as f32, y as f32);
    let get = |x: usize, y: usize| grid.data[y * w + x];
    let low = get(x, y) + (get(x + 1, y) - get(x, y)) * t.x;
    let high = get(x, y + 1) + (get(x + 1, y + 1) - get(x, y + 1)) * t.x;
    low + (high - low) * t.y
}
