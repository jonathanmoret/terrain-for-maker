//! Hauteurs minimale et maximale autorisées, mesurées depuis le sol de départ.

use crate::heightfield::{Heightfield, Rect};
use crate::history::History;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Écart minimal entre les deux limites.
pub const MIN_GAP_MM: f32 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub min_mm: f32,
    pub max_mm: f32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            min_mm: -10.0,
            max_mm: 40.0,
        }
    }
}

impl Limits {
    pub fn is_valid(&self) -> bool {
        self.min_mm.is_finite() && self.max_mm.is_finite() && self.min_mm < self.max_mm
    }

    /// Retient une hauteur modifiée dans les limites. Un point qui se trouvait
    /// déjà au-delà peut revenir, mais pas s'éloigner davantage : baisser une
    /// limite ne coupe donc pas le relief au premier coup de pinceau.
    pub fn hold(&self, before: f32, after: f32) -> f32 {
        after.clamp(self.min_mm.min(before), self.max_mm.max(before))
    }

    pub fn contains(&self, (lo, hi): (f32, f32)) -> bool {
        lo >= self.min_mm && hi <= self.max_mm
    }

    /// Étire tout le relief : son point bas arrive au minimum et son point
    /// haut au maximum. Sans effet sur un terrain plat.
    pub fn stretch(&self, field: &mut Heightfield, history: &mut History) -> Option<Rect> {
        let (lo, hi) = field.min_max();
        if hi - lo < 1e-4 {
            return None;
        }
        let rect = field.full_rect();
        history.begin();
        history.record(field, rect);
        let (min, max) = (self.min_mm, self.max_mm);
        field.data_mut().par_iter_mut().for_each(|h| {
            let t = (*h - lo) / (hi - lo);
            *h = (min * (1.0 - t) + max * t).clamp(min, max);
        });
        field.refresh_bounds(rect);
        history.commit();
        Some(rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        min_mm: -5.0,
        max_mm: 30.0,
    };

    #[test]
    fn stretching_reaches_both_limits_and_keeps_the_shape() {
        let data: Vec<f32> = (0..101 * 101)
            .map(|i| (i % 101) as f32 * 0.1 + 2.0)
            .collect();
        let mut f = Heightfield::from_data(101, 101, 1.0, data.clone());
        let mut h = History::default();
        assert!(LIMITS.stretch(&mut f, &mut h).is_some());
        assert_eq!(f.min_max(), (-5.0, 30.0));
        assert!((f.get(50, 10) - 12.5).abs() < 1e-3);
        h.undo(&mut f);
        assert_eq!(f.data(), data);
    }

    #[test]
    fn a_flat_terrain_is_not_stretched() {
        let mut f = Heightfield::flat(100.0, 100.0, 1.0);
        let mut h = History::default();
        assert!(LIMITS.stretch(&mut f, &mut h).is_none());
        assert!(!h.can_undo());
    }

    #[test]
    fn a_point_beyond_a_limit_can_only_come_back() {
        assert_eq!(LIMITS.hold(10.0, 50.0), 30.0);
        assert_eq!(LIMITS.hold(0.0, -20.0), -5.0);
        assert_eq!(LIMITS.hold(40.0, 45.0), 40.0);
        assert_eq!(LIMITS.hold(40.0, 35.0), 35.0);
    }
}
