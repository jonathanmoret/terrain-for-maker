//! Tracé en lignes parallèles. L'écart entre deux lignes est constant quand
//! on le mesure sur la surface du terrain : vues de dessus, elles se
//! rapprochent donc dans les pentes.

use crate::drawing::{Drawing, Ink, Path, clip};
use crate::surface::Surface;
use glam::Vec2;
use rayon::prelude::*;

const TOLERANCE_MM: f32 = 0.02;
/// Points calculés au plus de chaque côté du départ. Au-delà, les lignes se
/// touchent et le fichier devient inutilisable.
const MAX_POINTS: usize = 10_000_000;

/// Endroit où une ligne reste droite. Les autres se décalent à partir d'elle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    Middle,
    Edge,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// Écart mesuré sur la surface.
    pub spacing_mm: f32,
    /// Multiplie les hauteurs avant de mesurer l'écart, pour exagérer le
    /// relief.
    pub height_scale: f32,
    /// Direction des lignes : 0 de gauche à droite, 90 du bas vers le haut.
    pub angle_deg: f32,
    pub start: Start,
    /// Taille des détails ignorés. Sans cela, un sol rugueux resserrerait
    /// les lignes partout.
    pub smooth_mm: f32,
    pub frame: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            spacing_mm: 2.0,
            height_scale: 1.0,
            angle_deg: 0.0,
            start: Start::Middle,
            smooth_mm: 1.0,
            frame: true,
        }
    }
}

/// Passages des lignes le long d'une coupe perpendiculaire, d'un côté du
/// départ.
struct Crossings {
    /// Distance au départ, vue de dessus, de chaque ligne sur le terrain.
    at: Vec<f32>,
    /// Fin de la coupe, vue de dessus et mesurée sur la surface.
    end: (f32, f64),
}

impl Crossings {
    /// Distance au départ de la ligne `k`. Hors du terrain, le sol est plat.
    fn line(&self, k: usize, first: f32, spacing: f32) -> f32 {
        self.at.get(k).copied().unwrap_or_else(|| {
            let beyond = first as f64 + k as f64 * spacing as f64 - self.end.1;
            self.end.0 + beyond as f32
        })
    }
}

/// Trace les lignes, ou rien si elles sont trop nombreuses.
pub fn lines(surface: Surface, settings: &Settings) -> Option<Drawing> {
    let size = surface.size();
    let mut surface = surface.smoothed(settings.smooth_mm);
    if settings.height_scale != 1.0 {
        let heights = surface.grid.data.par_iter_mut();
        heights.for_each(|h| *h *= settings.height_scale);
    }
    let along = Vec2::from_angle(settings.angle_deg.to_radians());
    let across = along.perp();
    let center = size * 0.5;
    // Demi-largeurs du terrain dans les axes des lignes.
    let half_along = (size * along.abs()).element_sum() * 0.5;
    let half_across = (size * across.abs()).element_sum() * 0.5;
    let fine = surface.step.min_element();
    let columns = (2.0 * half_along / (settings.spacing_mm * 0.25).clamp(fine, 0.5)).ceil();
    let position = |i: usize| (i as f32 / columns * 2.0 - 1.0) * half_along;

    let most = MAX_POINTS / (columns as usize + 1);

    // Du milieu vers chaque côté, ou d'un bord à l'autre.
    let sides: &[(f32, f32, f32)] = match settings.start {
        Start::Middle => &[(0.0, 1.0, 0.0), (0.0, -1.0, 1.0)],
        Start::Edge => &[(-1.0, 1.0, 0.5)],
    };
    let mut lines: Vec<(f32, Vec<Vec2>)> = Vec::new();
    for &(start, direction, offset) in sides {
        let start = start * half_across;
        let length = if start < 0.0 {
            2.0 * half_across
        } else {
            half_across
        };
        let first = offset * settings.spacing_mm;
        let crossings: Option<Vec<Crossings>> = (0..=columns as usize)
            .into_par_iter()
            .map(|i| {
                let from = center + along * position(i) + across * start;
                let toward = across * direction;
                let spacing = settings.spacing_mm;
                cross(&surface, from, toward, length, first, spacing, most)
            })
            .collect();
        let crossings = crossings?;
        let count = crossings.iter().map(|c| c.at.len()).max().unwrap_or(0);
        lines.extend((0..count).map(|k| {
            let points = crossings
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let v = start + direction * c.line(k, first, settings.spacing_mm);
                    center + along * position(i) + across * v
                })
                .collect();
            (direction * (k as f32 + offset), points)
        }));
    }
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut paths: Vec<(Ink, Path)> = lines
        .par_iter()
        .enumerate()
        .flat_map(|(i, (_, points))| {
            let mut parts = clip(points, size);
            if i % 2 == 1 {
                // Une ligne sur deux repart en sens inverse : la machine fait
                // moins de trajets à vide.
                parts.reverse();
                parts.iter_mut().for_each(|p| p.reverse());
            }
            parts
        })
        .map(|points| (Ink::Engrave, Path::open(points).simplified(TOLERANCE_MM)))
        .filter(|(_, p)| p.length() > 0.1)
        .collect();
    if settings.frame {
        paths.push((Ink::Cut, Path::rectangle(size)));
    }
    Some(Drawing { size, paths })
}

/// Avance sur la surface et note chaque multiple de l'écart, `most` fois au
/// plus.
fn cross(
    surface: &Surface,
    from: Vec2,
    toward: Vec2,
    length: f32,
    first: f32,
    spacing: f32,
    most: usize,
) -> Option<Crossings> {
    let size = surface.size();
    let steps = (length / surface.step.min_element()).ceil().max(1.0) as usize;
    let step = length / steps as f32;
    let inside = |p: Vec2| p.cmpge(Vec2::splat(-1e-3)).all() && p.cmple(size + 1e-3).all();
    let mut at = Vec::new();
    // Une longue marche en petits pas demande plus de précision.
    let mut walked = 0.0f64;
    let target = |k: usize| first as f64 + k as f64 * spacing as f64;
    let mut before = None;
    if first <= 0.0 {
        at.push(0.0);
    }
    for i in 0..=steps {
        let p = from + toward * (i as f32 * step);
        let height = inside(p).then(|| surface.at(p));
        if i > 0 {
            let rise = match (before, height) {
                (Some(a), Some(b)) => b - a,
                _ => 0.0f32,
            };
            let part = step.hypot(rise) as f64;
            while target(at.len()) <= walked + part {
                if at.len() >= most {
                    return None;
                }
                let missing = (target(at.len()) - walked) / part;
                at.push(((i - 1) as f32 + missing as f32) * step);
            }
            walked += part;
        }
        before = height;
    }
    Some(Crossings {
        at,
        end: (length, walked),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heightfield::Heightfield;

    fn surface(f: impl Fn(f32, f32) -> f32) -> Surface {
        let data = (0..401 * 401)
            .map(|i| f((i % 401) as f32 * 0.25, (i / 401) as f32 * 0.25))
            .collect();
        Surface::new(&Heightfield::from_data(401, 401, 0.25, data))
    }

    fn settings(spacing_mm: f32, angle_deg: f32) -> Settings {
        Settings {
            spacing_mm,
            angle_deg,
            smooth_mm: 0.0,
            frame: false,
            ..Default::default()
        }
    }

    #[test]
    fn a_flat_terrain_gives_straight_even_lines() {
        for start in [Start::Middle, Start::Edge] {
            let s = Settings {
                start,
                ..settings(5.0, 0.0)
            };
            let d = lines(surface(|_, _| 7.0), &s).unwrap();
            assert!((19..=21).contains(&d.paths.len()), "{}", d.paths.len());
            for (i, (_, p)) in d.paths.iter().enumerate() {
                assert_eq!(p.points.len(), 2);
                assert!((p.length() - 100.0).abs() < 1e-2);
                let first = d.paths[0].1.points[0].y;
                assert!((p.points[0].y - first - i as f32 * 5.0).abs() < 1e-2);
            }
        }
    }

    #[test]
    fn a_steep_slope_brings_the_lines_closer_seen_from_above() {
        // Pente de 60° : 5 mm sur la surface font 2,5 mm vus de dessus.
        let slope = 60f32.to_radians().tan();
        let d = lines(surface(|_, y| y * slope), &settings(5.0, 0.0)).unwrap();
        let y: Vec<f32> = d.paths.iter().map(|p| p.1.points[0].y).collect();
        for pair in y.windows(2) {
            assert!((pair[1] - pair[0] - 2.5).abs() < 0.01, "{pair:?}");
        }
    }

    #[test]
    fn the_gap_measured_on_the_surface_is_constant_over_a_hill() {
        let hill =
            |x: f32, y: f32| 25.0 * (-((x - 50.0).powi(2) + (y - 50.0).powi(2)) / 400.0).exp();
        let s = surface(hill);
        let d = lines(s.clone(), &settings(3.0, 0.0)).unwrap();
        // Coupe au milieu : la longueur de surface entre deux lignes.
        let mut y: Vec<f32> = d
            .paths
            .iter()
            .filter_map(|(_, p)| {
                p.points.windows(2).find_map(|w| {
                    let t = (50.0 - w[0].x) / (w[1].x - w[0].x);
                    (0.0..1.0).contains(&t).then(|| w[0].lerp(w[1], t).y)
                })
            })
            .collect();
        y.sort_by(f32::total_cmp);
        for pair in y.windows(2) {
            let n = 200;
            let at = |i: usize| pair[0] + (pair[1] - pair[0]) * i as f32 / n as f32;
            let length: f32 = (0..n)
                .map(|i| (at(i + 1) - at(i)).hypot(hill(50.0, at(i + 1)) - hill(50.0, at(i))))
                .sum();
            assert!((length - 3.0).abs() < 0.08, "{length}");
        }
        // Les lignes ne se croisent pas et se courbent.
        assert!(d.paths.iter().any(|p| p.1.points.len() > 10));
    }

    #[test]
    fn a_height_multiplier_brings_the_lines_closer() {
        // Pente de 1 pour 10, multipliée par 20 : 2 pour 1.
        let gentle = |scale| Settings {
            height_scale: scale,
            ..settings(5.0, 0.0)
        };
        for (scale, gap) in [(1.0, 5.0 / 1.01f32.sqrt()), (20.0, 5.0 / 5f32.sqrt())] {
            let d = lines(surface(|_, y| y * 0.1), &gentle(scale)).unwrap();
            let y: Vec<f32> = d.paths.iter().map(|p| p.1.points[0].y).collect();
            for pair in y.windows(2) {
                assert!((pair[1] - pair[0] - gap).abs() < 0.01, "{pair:?} {gap}");
            }
        }
        // Un sol plat reste le même.
        let flat = |scale| lines(surface(|_, _| 7.0), &gentle(scale));
        assert_eq!(flat(1.0), flat(100.0));
    }

    #[test]
    fn too_many_lines_are_refused() {
        let s = Settings {
            height_scale: 100.0,
            ..settings(0.2, 0.0)
        };
        assert!(lines(surface(|_, y| y * 5.0), &s).is_none());
    }

    #[test]
    fn turned_lines_stay_on_the_terrain() {
        for angle in [30.0, 45.0, 90.0, 135.0] {
            let d = lines(
                surface(|x, y| (x * 0.2).sin() * y * 0.05),
                &settings(4.0, angle),
            )
            .unwrap();
            let area = d.length(Ink::Engrave) * 4.0;
            assert!((9_000.0..13_000.0).contains(&area), "{angle} {area}");
            for p in d.paths.iter().flat_map(|p| &p.1.points) {
                assert!(p.cmpge(Vec2::ZERO).all() && p.cmple(Vec2::splat(100.0)).all());
            }
        }
    }
}
