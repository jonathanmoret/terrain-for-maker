//! Grille de travail : une image de hauteurs plus petite ou plus grande que
//! le terrain, et le passage de l'une à l'autre.

use crate::heightfield::Heightfield;
use glam::Vec2;
use rayon::prelude::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
}

impl Grid {
    pub fn new(width: usize, height: usize, data: Vec<f32>) -> Self {
        assert!(width > 0 && height > 0 && data.len() == width * height);
        Self {
            width,
            height,
            data,
        }
    }

    /// Copie du terrain dont le grand côté compte `side` points.
    pub fn from_field(field: &Heightfield, side: usize) -> Self {
        let (cols, rows) = (field.cols(), field.rows());
        let ratio = (side - 1) as f32 / (cols.max(rows) - 1) as f32;
        let width = (((cols - 1) as f32 * ratio).round() as usize + 1).max(2);
        let height = (((rows - 1) as f32 * ratio).round() as usize + 1).max(2);
        let source = Self::new(cols, rows, field.data().to_vec());
        source.resampled(width, height)
    }

    /// La même surface, bord à bord, avec un autre nombre de points.
    pub fn resampled(&self, width: usize, height: usize) -> Self {
        if (width, height) == (self.width, self.height) {
            return self.clone();
        }
        let ratio = |from: usize, to: usize| (from - 1) as f32 / (to - 1).max(1) as f32;
        let scale = Vec2::new(ratio(self.width, width), ratio(self.height, height));
        self.mapped(width, height, scale, Vec2::ZERO)
    }

    /// Remplit une grille dont le point (x, y) vient de `origin + (x, y) *
    /// scale`, en points de celle-ci. Une réduction fait la moyenne des
    /// points, un agrandissement les relie par une courbe douce.
    pub fn mapped(&self, width: usize, height: usize, scale: Vec2, origin: Vec2) -> Self {
        let columns = kernels(width, self.width, scale.x, origin.x);
        let lines = kernels(height, self.height, scale.y, origin.y);
        let mut data = vec![0.0; width * height];
        data.par_chunks_mut(width)
            .with_min_len(8)
            .enumerate()
            .for_each_init(
                || vec![0.0f32; self.width],
                |blend, (y, out)| {
                    let (first, weights) = &lines[y];
                    blend.fill(0.0);
                    for (k, w) in weights.iter().enumerate() {
                        let row = (first + k) * self.width;
                        for (b, v) in blend.iter_mut().zip(&self.data[row..row + self.width]) {
                            *b += v * w;
                        }
                    }
                    for (o, (first, weights)) in out.iter_mut().zip(&columns) {
                        *o = weights
                            .iter()
                            .zip(&blend[*first..])
                            .map(|(w, v)| w * v)
                            .sum();
                    }
                },
            );
        Self::new(width, height, data)
    }

    /// Adoucit sur `radius` points, trois fois de suite : proche d'un flou
    /// gaussien.
    pub fn blurred(mut self, radius: f32) -> Self {
        if radius <= 0.0 {
            return self;
        }
        for _ in 0..3 {
            self = self.blur_lines(radius).transposed();
            self = self.blur_lines(radius).transposed();
        }
        self
    }

    fn blur_lines(&self, radius: f32) -> Self {
        let whole = radius as usize;
        let part = radius - whole as f32;
        let last = self.width as isize - 1;
        let mut data = vec![0.0; self.data.len()];
        data.par_chunks_mut(self.width)
            .zip(self.data.par_chunks(self.width))
            .for_each(|(out, line)| {
                let at = |x: isize| line[x.clamp(0, last) as usize] as f64;
                let reach = whole as isize;
                let mut sum: f64 = (-reach..=reach).map(at).sum();
                for (x, o) in (0isize..).zip(out) {
                    let edges = (at(x - reach - 1) + at(x + reach + 1)) * part as f64;
                    *o = ((sum + edges) / (2.0 * radius as f64 + 1.0)) as f32;
                    sum += at(x + reach + 1) - at(x - reach);
                }
            });
        Self::new(self.width, self.height, data)
    }

    fn transposed(&self) -> Self {
        let mut data = vec![0.0; self.data.len()];
        data.par_chunks_mut(self.height)
            .enumerate()
            .for_each(|(x, line)| {
                for (y, v) in line.iter_mut().enumerate() {
                    *v = self.data[y * self.width + x];
                }
            });
        Self::new(self.height, self.width, data)
    }

    pub fn min_max(&self) -> (f32, f32) {
        self.data
            .par_iter()
            .fold(
                || (f32::INFINITY, f32::NEG_INFINITY),
                |(lo, hi), &v| (lo.min(v), hi.max(v)),
            )
            .reduce(
                || (f32::INFINITY, f32::NEG_INFINITY),
                |a, b| (a.0.min(b.0), a.1.max(b.1)),
            )
    }
}

/// Pour chaque point voulu, les points de départ et leur poids.
fn kernels(count: usize, source: usize, scale: f32, origin: f32) -> Vec<(usize, Vec<f32>)> {
    let last = source as isize - 1;
    (0..count)
        .map(|i| {
            let center = origin + i as f32 * scale;
            let mut raw: Vec<(isize, f32)> = Vec::new();
            if scale > 1.0 {
                let lo = (center - scale).ceil() as isize;
                let hi = (center + scale).floor() as isize;
                raw.extend((lo..=hi).map(|k| (k, 1.0 - (k as f32 - center).abs() / scale)));
            } else {
                // Courbe de Catmull-Rom.
                let k = center.floor();
                let t = center - k;
                let (t2, t3) = (t * t, t * t * t);
                let weights = [
                    -0.5 * t + t2 - 0.5 * t3,
                    1.0 - 2.5 * t2 + 1.5 * t3,
                    0.5 * t + 2.0 * t2 - 1.5 * t3,
                    -0.5 * t2 + 0.5 * t3,
                ];
                raw.extend(weights.iter().zip(k as isize - 1..).map(|(&w, k)| (k, w)));
            }
            // Au-delà du bord, le dernier point se répète.
            let inside = |k: isize| k.clamp(0, last) as usize;
            let first = raw.iter().map(|r| inside(r.0)).min().unwrap_or(0);
            let end = raw.iter().map(|r| inside(r.0)).max().unwrap_or(0);
            let mut weights = vec![0.0; end - first + 1];
            for (k, w) in &raw {
                weights[inside(*k) - first] += w;
            }
            let total: f32 = weights.iter().sum();
            weights.iter_mut().for_each(|w| *w /= total);
            (first, weights)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slope(width: usize, height: usize) -> Grid {
        let data = (0..width * height)
            .map(|i| (i % width) as f32 / (width - 1) as f32 + (i / width) as f32)
            .collect();
        Grid::new(width, height, data)
    }

    #[test]
    fn resampling_keeps_a_slope_in_both_directions() {
        for (from, to) in [(40, 300), (300, 40), (50, 50)] {
            let g = slope(from, 10).resampled(to, 10);
            assert_eq!((g.width, g.height), (to, 10));
            for x in to / 8..to - to / 8 {
                let expected = x as f32 / (to - 1) as f32 + 5.0;
                assert!(
                    (g.data[5 * to + x] - expected).abs() < 2e-3,
                    "{from} {to} {x}"
                );
            }
        }
    }

    #[test]
    fn blurring_keeps_the_mean_and_flat_areas() {
        let flat = Grid::new(20, 30, vec![4.0; 600]).blurred(3.5);
        assert!(flat.data.iter().all(|v| (v - 4.0).abs() < 1e-5));
        let mut data = vec![0.0; 41 * 41];
        data[20 * 41 + 20] = 100.0;
        let g = Grid::new(41, 41, data).blurred(1.5);
        assert!((g.data.iter().sum::<f32>() - 100.0).abs() < 1e-2);
        assert!(g.data[20 * 41 + 20] < 20.0);
        assert!((g.data[20 * 41 + 18] - g.data[18 * 41 + 20]).abs() < 1e-5);
    }

    #[test]
    fn a_grid_follows_the_proportions_of_the_terrain() {
        let f = Heightfield::flat(400.0, 100.0, 1.0);
        let g = Grid::from_field(&f, 201);
        assert_eq!((g.width, g.height), (201, 51));
    }
}
