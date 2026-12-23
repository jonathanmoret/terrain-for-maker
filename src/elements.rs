//! Couche d'éléments posés sur le plan : des points et des droites, qui
//! soulèvent le sol autour d'eux ou d'où partent des ondes. Ils restent
//! modifiables et ne se mélangent pas au travail des pinceaux.

use crate::heightfield::{Heightfield, Rect, accumulate};
use glam::Vec2;
use serde::{Deserialize, Serialize};

pub const MAX_ELEMENTS: usize = 5_000;
pub const MIN_RADIUS_MM: f32 = 1.0;
pub const MAX_RADIUS_MM: f32 = 500.0;
pub const MAX_HEIGHT_MM: f32 = 300.0;
pub const MIN_WAVELENGTH_MM: f32 = 0.5;
pub const MAX_WAVELENGTH_MM: f32 = 500.0;
/// Borne de sécurité : une onde qui s'amplifie grandit vite.
const CEILING_MM: f32 = 10_000.0;

/// Force de l'effet selon la distance : 0 au centre, 1 au bord.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    Soft,
    Linear,
    Dome,
    Peak,
    Plateau,
    /// Valeurs à 0, 25, 50 et 75 % du rayon. Le bord vaut toujours zéro.
    Custom([f32; 4]),
}

impl Curve {
    pub fn eval(&self, d: f32) -> f32 {
        if d >= 1.0 {
            return 0.0;
        }
        let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
        match *self {
            Curve::Soft => smooth(1.0 - d),
            Curve::Linear => 1.0 - d,
            Curve::Dome => (1.0 - d * d).sqrt(),
            Curve::Peak => (1.0 - d) * (1.0 - d),
            Curve::Plateau => smooth((2.0 * (1.0 - d)).min(1.0)),
            Curve::Custom(v) => interpolate([v[0], v[1], v[2], v[3], 0.0], d * 4.0),
        }
    }

    /// Valeurs aux quatre poignées, pour partir d'une forme prête à l'emploi.
    pub fn handles(&self) -> [f32; 4] {
        match self {
            Curve::Custom(v) => *v,
            curve => [0.0, 0.25, 0.5, 0.75].map(|d| curve.eval(d)),
        }
    }

    fn is_valid(&self) -> bool {
        match self {
            Curve::Custom(v) => v.iter().all(|v| (-1.0..=1.0).contains(v)),
            _ => true,
        }
    }
}

/// Interpolation cubique monotone : la courbe passe par les poignées et ne
/// dépasse jamais entre deux.
fn interpolate(v: [f32; 5], x: f32) -> f32 {
    let i = (x as usize).min(3);
    let t = x - i as f32;
    let slope = |k: usize| v[k + 1] - v[k];
    let tangent = |k: usize| {
        if k == 0 || k == 4 {
            // Sommet et bord arrondis.
            return 0.0;
        }
        let (a, b) = (slope(k - 1), slope(k));
        if a * b <= 0.0 {
            0.0
        } else {
            2.0 * a * b / (a + b)
        }
    };
    let (m0, m1) = (tangent(i), tangent(i + 1));
    let (t2, t3) = (t * t, t * t * t);
    v[i] * (2.0 * t3 - 3.0 * t2 + 1.0)
        + m0 * (t3 - 2.0 * t2 + t)
        + v[i + 1] * (3.0 * t2 - 2.0 * t3)
        + m1 * (t3 - t2)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaveShape {
    Sine,
    Triangle,
    Square,
    Sawtooth,
}

impl WaveShape {
    /// Hauteur entre -1 et 1. `t` compte les longueurs d'onde, avec une crête
    /// à zéro : une sinusoïde part ainsi sans pointe ni pli.
    pub fn eval(self, t: f32) -> f32 {
        let t = t - t.floor();
        // Distance à la crête la plus proche, de 0 à 1.
        let away = 2.0 * t.min(1.0 - t);
        match self {
            WaveShape::Sine => (std::f32::consts::TAU * t).cos(),
            WaveShape::Triangle => 1.0 - 2.0 * away,
            // Des flancs très raides, mais pas verticaux : ils s'impriment.
            WaveShape::Square => ((0.5 - away) * 16.0).clamp(-1.0, 1.0),
            WaveShape::Sawtooth => {
                if t < 0.94 {
                    1.0 - 2.0 * t / 0.94
                } else {
                    2.0 * (t - 0.94) / 0.06 - 1.0
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wave {
    /// Hauteur d'une crête au départ, au-dessus du niveau moyen.
    pub amplitude_mm: f32,
    pub wavelength_mm: f32,
    pub shape: WaveShape,
    /// Décalage, en longueurs d'onde.
    pub phase: f32,
    /// Part de l'amplitude perdue à chaque longueur d'onde. Une valeur
    /// négative amplifie l'onde.
    pub damping: f32,
    /// Distance où l'onde s'arrête, ou tout le terrain.
    pub reach_mm: Option<f32>,
}

impl Default for Wave {
    fn default() -> Self {
        Self {
            amplitude_mm: 3.0,
            wavelength_mm: 20.0,
            shape: WaveShape::Sine,
            phase: 0.0,
            damping: 0.0,
            reach_mm: None,
        }
    }
}

impl Wave {
    pub fn eval(&self, d_mm: f32) -> f32 {
        let fade = match self.reach_mm {
            Some(reach) if d_mm >= reach => return 0.0,
            Some(reach) => {
                // La dernière demi-longueur d'onde s'éteint en douceur.
                let t = ((reach - d_mm) / (self.wavelength_mm * 0.5).min(reach)).min(1.0);
                t * t * (3.0 - 2.0 * t)
            }
            None => 1.0,
        };
        let waves = d_mm / self.wavelength_mm;
        // Une amplification sur de nombreuses ondes reste un nombre fini.
        let gain = (1.0 - self.damping).powf(waves).min(1e6);
        let amplitude = self.amplitude_mm * gain;
        fade * amplitude.clamp(-CEILING_MM, CEILING_MM) * self.shape.eval(waves - self.phase)
    }

    /// Convertit une atténuation donnée tous les 100 mm, comme dans les
    /// premiers projets.
    pub fn with_damping_per_100mm(self, damping: f32) -> Self {
        let kept = (1.0 - damping).powf(self.wavelength_mm / 100.0);
        Self {
            damping: (1.0 - kept).clamp(-1.0, 0.99),
            ..self
        }
    }

    fn is_valid(&self) -> bool {
        self.amplitude_mm.abs() <= CEILING_MM
            && (MIN_WAVELENGTH_MM..=MAX_WAVELENGTH_MM).contains(&self.wavelength_mm)
            && self.phase.is_finite()
            && (-1.0..1.0).contains(&self.damping)
            && self.reach_mm.is_none_or(|r| r.is_finite() && r > 0.0)
    }
}

/// Une bosse, ou un creux si sa hauteur est négative.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bump {
    pub height_mm: f32,
    /// Distance de diffusion, de chaque côté pour une droite.
    pub radius_mm: f32,
    pub curve: Curve,
}

impl Default for Bump {
    fn default() -> Self {
        Self {
            height_mm: 20.0,
            radius_mm: 40.0,
            curve: Curve::Soft,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Bump(Bump),
    Wave(Wave),
}

impl Effect {
    pub fn eval(&self, d_mm: f32) -> f32 {
        match self {
            Effect::Bump(b) => b.height_mm * b.curve.eval(d_mm / b.radius_mm),
            Effect::Wave(w) => w.eval(d_mm),
        }
    }

    /// Distance au-delà de laquelle l'effet est nul.
    pub fn reach_mm(&self) -> Option<f32> {
        match self {
            Effect::Bump(b) => Some(b.radius_mm),
            Effect::Wave(w) => w.reach_mm,
        }
    }

    /// Multiplie les hauteurs.
    pub fn scale(&mut self, factor: f32) {
        let height = match self {
            Effect::Bump(b) => &mut b.height_mm,
            Effect::Wave(w) => &mut w.amplitude_mm,
        };
        *height = (*height * factor).clamp(-CEILING_MM, CEILING_MM);
    }

    fn is_valid(&self) -> bool {
        match self {
            Effect::Bump(b) => {
                b.height_mm.abs() <= CEILING_MM
                    && (MIN_RADIUS_MM..=MAX_RADIUS_MM).contains(&b.radius_mm)
                    && b.curve.is_valid()
            }
            Effect::Wave(w) => w.is_valid(),
        }
    }
}

/// Endroit d'où l'effet se diffuse.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Point([f32; 2]),
    Line {
        a: [f32; 2],
        b: [f32; 2],
        /// La droite continue au-delà de ses deux points, jusqu'aux bords.
        endless: bool,
    },
}

impl Origin {
    pub fn line(a: Vec2, b: Vec2) -> Self {
        Self::Line {
            a: a.into(),
            b: b.into(),
            endless: false,
        }
    }

    /// Point de la droite le plus proche de `p`, ou le point lui-même.
    pub fn nearest(&self, p: Vec2) -> Vec2 {
        match *self {
            Origin::Point(a) => a.into(),
            Origin::Line { a, b, endless } => {
                let (a, ab) = (Vec2::from(a), Vec2::from(b) - Vec2::from(a));
                let length2 = ab.length_squared();
                if length2 < 1e-12 {
                    return a;
                }
                let t = (p - a).dot(ab) / length2;
                a + ab * if endless { t } else { t.clamp(0.0, 1.0) }
            }
        }
    }

    pub fn distance(&self, p: Vec2) -> f32 {
        p.distance(self.nearest(p))
    }

    /// Extrémités, confondues pour un point.
    pub fn ends(&self) -> [Vec2; 2] {
        match *self {
            Origin::Point(a) => [a.into(); 2],
            Origin::Line { a, b, .. } => [a.into(), b.into()],
        }
    }

    pub fn translate(&mut self, by: Vec2) {
        let shift = |p: &mut [f32; 2]| *p = (Vec2::from(*p) + by).into();
        match self {
            Origin::Point(a) => shift(a),
            Origin::Line { a, b, .. } => {
                shift(a);
                shift(b);
            }
        }
    }

    fn is_valid(&self) -> bool {
        self.ends()
            .iter()
            .all(|p| p.is_finite() && p.abs().max_element() < 1e5)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Element {
    pub origin: Origin,
    pub effect: Effect,
}

impl Element {
    pub fn is_valid(&self) -> bool {
        self.origin.is_valid() && self.effect.is_valid()
    }

    /// Zone du terrain que cet élément peut modifier.
    pub fn rect(&self, field: &Heightfield) -> Option<Rect> {
        let endless = matches!(self.origin, Origin::Line { endless: true, .. });
        match self.effect.reach_mm() {
            Some(reach) if !endless => {
                let [a, b] = self.origin.ends();
                field.rect_between(a.min(b) - reach, a.max(b) + reach)
            }
            _ => Some(field.full_rect()),
        }
    }
}

/// Résultat là où plusieurs bosses se recouvrent. Les ondes, elles,
/// s'additionnent toujours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Combine {
    /// Les hauteurs s'additionnent.
    #[default]
    Add,
    /// Le plus haut l'emporte, et le plus creux pour les creux.
    Strongest,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub elements: Vec<Element>,
    pub combine: Combine,
}

impl Layer {
    pub fn is_valid(&self) -> bool {
        self.elements.len() <= MAX_ELEMENTS && self.elements.iter().all(Element::is_valid)
    }

    /// Zone où ces deux versions de la couche peuvent donner un autre relief.
    pub fn difference(&self, other: &Self, field: &Heightfield) -> Option<Rect> {
        let mut dirty = None;
        for i in 0..self.elements.len().max(other.elements.len()) {
            let (a, b) = (self.elements.get(i), other.elements.get(i));
            if a != b || self.combine != other.combine {
                for e in [a, b].into_iter().flatten() {
                    accumulate(&mut dirty, e.rect(field));
                }
            }
        }
        dirty
    }

    /// Prépare le calcul des seuls éléments qui touchent `rect`.
    pub fn sampler(&self, field: &Heightfield, rect: Rect) -> Sampler {
        let elements = self
            .elements
            .iter()
            .filter(|e| e.rect(field).is_some_and(|r| r.overlaps(rect)))
            .map(|e| Prepared::new(e, field, rect))
            .collect();
        Sampler {
            spacing: field.spacing(),
            combine: self.combine,
            elements,
        }
    }
}

struct Prepared {
    origin: Origin,
    wave: bool,
    reach: f32,
    /// Hauteurs selon la distance, à intervalle régulier.
    table: Vec<f32>,
    /// Cases de la table par millimètre.
    density: f32,
}

impl Prepared {
    fn new(element: &Element, field: &Heightfield, rect: Rect) -> Self {
        // La distance la plus grande est atteinte dans un coin.
        let corner = |x: usize, y: usize| {
            element
                .origin
                .distance(Vec2::new(x as f32, y as f32) * field.spacing())
        };
        let farthest = corner(rect.x0, rect.y0)
            .max(corner(rect.x1, rect.y0))
            .max(corner(rect.x0, rect.y1))
            .max(corner(rect.x1, rect.y1));
        let reach = element.effect.reach_mm().unwrap_or(farthest + 1.0);
        let step = match &element.effect {
            Effect::Bump(_) => reach / 512.0,
            Effect::Wave(w) => w.wavelength_mm / 128.0,
        };
        let used = reach.min(farthest + 1.0);
        let count = (used / step).ceil() as usize + 2;
        Self {
            origin: element.origin,
            wave: matches!(element.effect, Effect::Wave(_)),
            reach: used,
            table: (0..count)
                .map(|i| element.effect.eval(i as f32 * step))
                .collect(),
            density: 1.0 / step,
        }
    }

    /// Colonnes de la ligne `y_mm` que l'élément peut atteindre.
    fn span(&self, y_mm: f32) -> (f32, f32) {
        match self.origin {
            Origin::Point([x, y]) => {
                let half = self.reach * self.reach - (y_mm - y) * (y_mm - y);
                let half = half.max(0.0).sqrt();
                (x - half, x + half)
            }
            Origin::Line { a, b, endless } => {
                if !endless {
                    return (a[0].min(b[0]) - self.reach, a[0].max(b[0]) + self.reach);
                }
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                if dy.abs() < 1e-6 {
                    return (f32::NEG_INFINITY, f32::INFINITY);
                }
                let middle = a[0] + (y_mm - a[1]) * dx / dy;
                let half = self.reach * dx.hypot(dy) / dy.abs();
                (middle - half, middle + half)
            }
        }
    }
}

/// Calcule la couche ligne par ligne.
pub struct Sampler {
    spacing: f32,
    combine: Combine,
    elements: Vec<Prepared>,
}

impl Sampler {
    pub fn is_empty(&self) -> bool {
        self.elements.is_empty()
    }

    /// Écrit dans `out` les hauteurs de la ligne `y`, à partir de la colonne
    /// `x0`.
    pub fn row(&self, x0: usize, y: usize, out: &mut [f32]) {
        out.fill(0.0);
        let strongest = self.combine == Combine::Strongest;
        let mut extremes = vec![[0.0f32; 2]; if strongest { out.len() } else { 0 }];
        let s = self.spacing;
        let y_mm = y as f32 * s;
        for e in &self.elements {
            let (lo, hi) = e.span(y_mm);
            let first = ((lo / s).floor().max(0.0) as usize).max(x0);
            let last = ((hi / s).ceil().max(0.0) as usize)
                .saturating_add(1)
                .min(x0 + out.len());
            for x in first..last {
                let d = e.origin.distance(Vec2::new(x as f32 * s, y_mm));
                if d >= e.reach {
                    continue;
                }
                let t = d * e.density;
                let i = (t as usize).min(e.table.len() - 2);
                let h = e.table[i] + (e.table[i + 1] - e.table[i]) * (t - i as f32);
                if strongest && !e.wave {
                    let [low, high] = &mut extremes[x - x0];
                    *low = low.min(h);
                    *high = high.max(h);
                } else {
                    out[x - x0] += h;
                }
            }
        }
        for (h, [low, high]) in out.iter_mut().zip(&extremes) {
            *h += low + high;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Curve; 6] = [
        Curve::Soft,
        Curve::Linear,
        Curve::Dome,
        Curve::Peak,
        Curve::Plateau,
        Curve::Custom([0.3, 1.0, 0.4, 0.1]),
    ];

    #[test]
    fn curves_end_at_zero_and_stay_in_range() {
        for curve in ALL {
            assert_eq!(curve.eval(1.0), 0.0);
            assert!(curve.eval(0.99999).abs() < 0.01);
            for i in 0..=100 {
                let v = curve.eval(i as f32 / 100.0);
                assert!((0.0..=1.0 + 1e-6).contains(&v), "{curve:?} {v}");
            }
        }
    }

    #[test]
    fn a_custom_curve_passes_through_its_handles() {
        let curve = Curve::Custom([0.2, 1.0, -0.5, 0.3]);
        for (d, v) in [(0.0, 0.2), (0.25, 1.0), (0.5, -0.5), (0.75, 0.3)] {
            assert!((curve.eval(d) - v).abs() < 1e-6);
        }
        assert_eq!(Curve::Linear.handles(), [1.0, 0.75, 0.5, 0.25]);
    }

    fn at(layer: &Layer, x: usize, y: usize) -> f32 {
        assert!(layer.is_valid());
        let field = Heightfield::flat(100.0, 100.0, 1.0);
        let mut row = vec![0.0; 101];
        layer.sampler(&field, field.full_rect()).row(0, y, &mut row);
        row[x]
    }

    fn bump(origin: Origin, height_mm: f32) -> Element {
        Element {
            origin,
            effect: Effect::Bump(Bump {
                height_mm,
                radius_mm: 20.0,
                curve: Curve::Linear,
            }),
        }
    }

    fn wave(origin: Origin, wave: Wave) -> Layer {
        Layer {
            elements: vec![Element {
                origin,
                effect: Effect::Wave(wave),
            }],
            ..Default::default()
        }
    }

    fn only(element: Element) -> Layer {
        Layer {
            elements: vec![element],
            ..Default::default()
        }
    }

    #[test]
    fn a_point_reaches_its_height_and_stops_at_its_radius() {
        let layer = only(bump(Origin::Point([50.0, 40.0]), 30.0));
        assert_eq!(at(&layer, 50, 40), 30.0);
        assert!((at(&layer, 60, 40) - 15.0).abs() < 1e-3);
        assert_eq!(at(&layer, 71, 40), 0.0);
        assert_eq!(at(&layer, 50, 61), 0.0);
    }

    #[test]
    fn a_line_spreads_on_both_sides_and_around_its_ends() {
        let line = Origin::line(Vec2::new(30.0, 50.0), Vec2::new(60.0, 50.0));
        let layer = only(bump(line, 30.0));
        assert_eq!((at(&layer, 30, 50), at(&layer, 45, 50)), (30.0, 30.0));
        assert!((at(&layer, 45, 60) - 15.0).abs() < 1e-3);
        assert!((at(&layer, 45, 40) - 15.0).abs() < 1e-3);
        assert!((at(&layer, 70, 50) - 15.0).abs() < 1e-3);
        assert_eq!(at(&layer, 81, 50), 0.0);
    }

    #[test]
    fn an_endless_line_crosses_the_whole_terrain() {
        let (a, b) = ([40.0, 40.0], [50.0, 50.0]);
        let endless = true;
        let layer = only(bump(Origin::Line { a, b, endless }, 30.0));
        for i in [0, 45, 100] {
            assert!((at(&layer, i, i) - 30.0).abs() < 1e-3, "{i}");
        }
        // À 10 mm de la droite, partout le long.
        let expected = 30.0 * (1.0 - 200f32.sqrt() / 20.0);
        assert!((at(&layer, 90, 70) - expected).abs() < 1e-2);
        assert!((at(&layer, 5, 25) - expected).abs() < 1e-2);
        assert_eq!(at(&layer, 0, 60), 0.0);
        let level = Origin::Line {
            a: [40.0, 30.0],
            b: [50.0, 30.0],
            endless,
        };
        assert_eq!(at(&only(bump(level, 30.0)), 100, 30), 30.0);
    }

    #[test]
    fn a_sine_wave_leaves_a_point_in_circles() {
        let layer = wave(Origin::Point([50.0, 50.0]), Wave::default());
        for (x, y, h) in [
            (50, 50, 3.0),
            (60, 50, -3.0),
            (50, 40, -3.0),
            (70, 50, 3.0),
            (55, 50, 0.0),
            (62, 66, 3.0), // À 20 mm, en diagonale.
        ] {
            assert!((at(&layer, x, y) - h).abs() < 0.01, "{x} {y}");
        }
    }

    #[test]
    fn a_wave_leaves_a_line_in_straight_crests() {
        let origin = Origin::Line {
            a: [30.0, 10.0],
            b: [30.0, 20.0],
            endless: true,
        };
        let layer = wave(origin, Wave::default());
        for y in [0, 37, 100] {
            assert!((at(&layer, 50, y) - 3.0).abs() < 0.01);
            assert!((at(&layer, 10, y) - 3.0).abs() < 0.01);
            assert!((at(&layer, 40, y) + 3.0).abs() < 0.01);
        }
    }

    #[test]
    fn damping_shrinks_or_grows_the_wave_with_distance() {
        // La part perdue se compte en longueurs d'onde, courtes ou longues.
        for wavelength_mm in [5.0, 40.0] {
            let crest = |damping, waves: f32| {
                Wave {
                    damping,
                    wavelength_mm,
                    ..Default::default()
                }
                .eval(waves * wavelength_mm)
            };
            assert!((crest(0.5, 1.0) - 1.5).abs() < 1e-3);
            assert!((crest(0.5, 2.0) - 0.75).abs() < 1e-3);
            assert!((crest(-0.5, 1.0) - 4.5).abs() < 1e-3);
            assert!((crest(0.0, 3.0) - 3.0).abs() < 1e-3);
        }
    }

    #[test]
    fn a_strong_growth_stays_finite() {
        let wave = Wave {
            amplitude_mm: 0.0,
            damping: -1.0,
            wavelength_mm: MIN_WAVELENGTH_MM,
            ..Default::default()
        };
        assert_eq!(wave.eval(700.0), 0.0);
        let wave = Wave {
            amplitude_mm: 1.0,
            ..wave
        };
        assert!(wave.eval(700.0).abs() <= CEILING_MM);
    }

    #[test]
    fn an_old_damping_keeps_the_same_shape() {
        let wave = Wave {
            wavelength_mm: 25.0,
            ..Default::default()
        }
        .with_damping_per_100mm(0.4);
        assert!((wave.eval(100.0) - 1.8).abs() < 1e-3);
        assert!((wave.eval(200.0) - 1.08).abs() < 1e-3);
    }

    #[test]
    fn a_wave_can_stop_at_a_distance() {
        let layer = wave(
            Origin::Point([50.0, 50.0]),
            Wave {
                reach_mm: Some(30.0),
                ..Default::default()
            },
        );
        assert!((at(&layer, 70, 50) - 3.0).abs() < 0.01);
        assert_eq!(at(&layer, 80, 50), 0.0);
        assert_eq!(at(&layer, 95, 50), 0.0);
    }

    #[test]
    fn every_wave_shape_repeats_and_uses_the_full_height() {
        use WaveShape::*;
        for shape in [Sine, Triangle, Square, Sawtooth] {
            let values: Vec<f32> = (0..1000).map(|i| shape.eval(i as f32 / 1000.0)).collect();
            let (lo, hi) = values
                .iter()
                .fold((1.0f32, -1.0f32), |(a, b), &v| (a.min(v), b.max(v)));
            assert!(
                lo < -0.99 && hi > 0.99 && lo >= -1.0 && hi <= 1.0,
                "{shape:?}"
            );
            assert!((shape.eval(0.3) - shape.eval(-1.7)).abs() < 1e-4);
        }
    }

    #[test]
    fn overlaps_follow_the_chosen_rule_and_waves_always_add() {
        let origin = Origin::Point([50.0, 50.0]);
        let mut layer = wave(origin, Wave::default());
        layer
            .elements
            .extend([30.0, 10.0, -4.0].map(|h| bump(origin, h)));
        assert_eq!(at(&layer, 50, 50), 39.0);
        layer.combine = Combine::Strongest;
        assert_eq!(at(&layer, 50, 50), 29.0);
    }

    #[test]
    fn a_point_outside_the_terrain_still_acts_on_its_edge() {
        let layer = only(bump(Origin::Point([-10.0, 50.0]), 30.0));
        assert!((at(&layer, 0, 50) - 15.0).abs() < 1e-3);
    }
}
