//! Hauteurs minimale et maximale autorisées, mesurées depuis le sol de départ.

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
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        min_mm: -5.0,
        max_mm: 30.0,
    };

    #[test]
    fn a_point_beyond_a_limit_can_only_come_back() {
        assert_eq!(LIMITS.hold(10.0, 50.0), 30.0);
        assert_eq!(LIMITS.hold(0.0, -20.0), -5.0);
        assert_eq!(LIMITS.hold(40.0, 45.0), 40.0);
        assert_eq!(LIMITS.hold(40.0, 35.0), 35.0);
    }
}
