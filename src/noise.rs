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

    /// Bruit simple, entre -1 et 1 environ. Une bosse mesure à peu près 1.
    pub fn at(&self, p: Vec2) -> f32 {
        const DIRECTIONS: [Vec2; 8] = {
            const D: f32 = std::f32::consts::FRAC_1_SQRT_2;
            [
                Vec2::new(1.0, 0.0),
                Vec2::new(D, D),
                Vec2::new(0.0, 1.0),
                Vec2::new(-D, D),
                Vec2::new(-1.0, 0.0),
                Vec2::new(-D, -D),
                Vec2::new(0.0, -1.0),
                Vec2::new(D, -D),
            ]
        };
        let cell = p.floor();
        let f = p - cell;
        let (x, y) = (cell.x as i32, cell.y as i32);
        let corner = |i: i32, j: i32| {
            let hash = self.hash(x.wrapping_add(i), y.wrapping_add(j));
            DIRECTIONS[(hash & 7) as usize].dot(f - Vec2::new(i as f32, j as f32))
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
    fn random_numbers_cover_the_unit_range() {
        let mut r = Random::new(1);
        let mean = (0..10_000).map(|_| r.unit()).sum::<f32>() / 10_000.0;
        assert!((mean - 0.5).abs() < 0.02);
    }
}
