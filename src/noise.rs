//! Bruit de Perlin : des ondulations irrégulières, sans répétition visible et
//! toujours identiques pour une même graine.

use glam::Vec2;

#[derive(Clone, Copy, Debug)]
pub struct Noise {
    seed: u32,
}

impl Noise {
    pub fn new(seed: u32) -> Self {
        Self { seed }
    }

    fn hash(&self, x: i32, y: i32) -> u32 {
        let mut h = self.seed ^ (x as u32).wrapping_mul(0x9E37_79B1);
        h = (h ^ (h >> 15)).wrapping_mul(0x85EB_CA77) ^ (y as u32).wrapping_mul(0xC2B2_AE3D);
        h = (h ^ (h >> 13)).wrapping_mul(0x27D4_EB2F);
        h ^ (h >> 16)
    }

    /// Direction de la pente à un coin de la grille.
    fn direction(&self, x: i32, y: i32) -> Vec2 {
        const D: f32 = std::f32::consts::FRAC_1_SQRT_2;
        const DIRECTIONS: [Vec2; 8] = [
            Vec2::new(1.0, 0.0),
            Vec2::new(D, D),
            Vec2::new(0.0, 1.0),
            Vec2::new(-D, D),
            Vec2::new(-1.0, 0.0),
            Vec2::new(-D, -D),
            Vec2::new(0.0, -1.0),
            Vec2::new(D, -D),
        ];
        DIRECTIONS[(self.hash(x, y) & 7) as usize]
    }

    /// Bruit simple, entre -1 et 1 environ. Une bosse mesure à peu près 1.
    pub fn at(&self, p: Vec2) -> f32 {
        let cell = p.floor();
        let f = p - cell;
        let (x, y) = (cell.x as i32, cell.y as i32);
        let corner = |i: i32, j: i32| {
            self.direction(x.wrapping_add(i), y.wrapping_add(j))
                .dot(f - Vec2::new(i as f32, j as f32))
        };
        let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
        let top = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * u.x;
        let bottom = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * u.x;
        (top + (bottom - top) * u.y) * 1.5
    }

    /// Additionne des détails de plus en plus fins. `rough` règle leur force.
    pub fn fractal(&self, p: Vec2, octaves: u32, rough: f32) -> f32 {
        let (mut sum, mut gain, mut scale) = (0.0, 1.0, 1.0);
        for i in 0..octaves {
            sum += gain * self.octave(i).at(p * scale + i as f32 * 17.3);
            gain *= rough;
            scale *= 2.0;
        }
        sum
    }

    /// Comme [`Self::fractal`], pour une ligne de points : le premier en
    /// `start`, les suivants tous les `step` vers la droite. Les points
    /// voisins partagent leurs calculs, ce qui est bien plus rapide.
    pub fn fractal_row(&self, start: Vec2, step: f32, octaves: u32, rough: f32, out: &mut [f32]) {
        out.fill(0.0);
        let (mut gain, mut scale) = (1.0, 1.0);
        for i in 0..octaves {
            let start = start * scale + i as f32 * 17.3;
            self.octave(i).add_row(start, step * scale, gain, out);
            gain *= rough;
            scale *= 2.0;
        }
    }

    fn add_row(&self, start: Vec2, step: f32, gain: f32, out: &mut [f32]) {
        let ease = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
        let row = start.y.floor();
        let (y, fy) = (row as i32, start.y - row);
        let v = ease(fy);
        let mut first = 0;
        while first < out.len() {
            let column = (start.x + first as f32 * step).floor();
            // Points qui restent dans la même case de la grille.
            let end = ((column + 1.0 - start.x) / step).ceil() as usize;
            let end = end.clamp(first + 1, out.len());
            let x = column as i32;
            let corner = |i: i32, j: i32| {
                let d = self.direction(x.wrapping_add(i), y.wrapping_add(j));
                (d.x, d.y * (fy - j as f32) - d.x * i as f32)
            };
            // Le long de la ligne, chaque coin donne une droite, et les deux
            // coins d'un même côté se mélangent toujours de la même façon.
            let mix = |a: (f32, f32), b: (f32, f32)| {
                (
                    (a.0 + (b.0 - a.0) * v) * 1.5 * gain,
                    (a.1 + (b.1 - a.1) * v) * 1.5 * gain,
                )
            };
            let left = mix(corner(0, 0), corner(0, 1));
            let right = mix(corner(1, 0), corner(1, 1));
            let offset = start.x - column;
            for (i, value) in out[first..end].iter_mut().enumerate() {
                let t = offset + (first + i) as f32 * step;
                let (l, r) = (left.0 * t + left.1, right.0 * t + right.1);
                *value += l + (r - l) * ease(t);
            }
            first = end;
        }
    }

    /// Même principe, mais les creux du bruit deviennent des crêtes vives.
    pub fn ridged(&self, p: Vec2, octaves: u32, rough: f32) -> f32 {
        let (mut sum, mut gain, mut scale, mut weight) = (0.0, 1.0, 1.0, 1.0f32);
        for i in 0..octaves {
            let ridge = 1.0
                - self
                    .octave(i)
                    .at(p * scale + i as f32 * 17.3)
                    .abs()
                    .min(1.0);
            // Les détails se concentrent près des crêtes, comme sur une montagne.
            let ridge = ridge * ridge * weight;
            sum += gain * ridge;
            weight = (ridge * 2.0).clamp(0.0, 1.0);
            gain *= rough;
            scale *= 2.0;
        }
        sum
    }

    fn octave(&self, i: u32) -> Self {
        Self::new(self.seed.wrapping_add(i.wrapping_mul(0x51_7C_C1)))
    }
}

/// Petit générateur pseudo-aléatoire, identique sur toutes les machines.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u32) -> Self {
        Self(seed as u64)
    }

    pub fn next_u32(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 32) as u32
    }

    /// Nombre entre 0 et 1.
    pub fn unit(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / (1 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_balanced_continuous_and_repeatable() {
        let n = Noise::new(7);
        let p = |i: usize| Vec2::new(i as f32 * 0.37 - 900.0, i as f32 * 0.11);
        let values: Vec<f32> = (0..20_000).map(|i| n.at(p(i))).collect();
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        assert!(mean.abs() < 0.02, "{mean}");
        assert!(values.iter().all(|v| v.abs() <= 1.2));
        assert!(values.iter().any(|v| *v > 0.6) && values.iter().any(|v| *v < -0.6));
        assert_eq!(n.at(p(5)), Noise::new(7).at(p(5)));
        assert_ne!(n.at(p(5)), Noise::new(8).at(p(5)));
        for i in 0..1000 {
            let q = p(i);
            assert!((n.at(q) - n.at(q + Vec2::splat(1e-3))).abs() < 0.02);
        }
    }

    #[test]
    fn a_row_matches_the_points_taken_one_by_one() {
        let n = Noise::new(5);
        for (start, step) in [
            (Vec2::new(-3.7, 2.2), 0.02),
            (Vec2::new(40.0, -9.0), 0.13),
            (Vec2::new(0.3, 0.6), 1.7),
        ] {
            let mut row = vec![9.0; 500];
            n.fractal_row(start, step, 3, 0.5, &mut row);
            for (i, value) in row.iter().enumerate() {
                let p = start + Vec2::new(i as f32 * step, 0.0);
                let expected = n.fractal(p, 3, 0.5);
                assert!((value - expected).abs() < 2e-3, "{i}: {value} {expected}");
            }
        }
    }

    #[test]
    fn random_numbers_cover_the_unit_range() {
        let mut r = Random::new(1);
        let mean = (0..10_000).map(|_| r.unit()).sum::<f32>() / 10_000.0;
        assert!((mean - 0.5).abs() < 0.02);
    }
}
