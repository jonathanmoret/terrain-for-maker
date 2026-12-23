//! Courbes de niveau, tracées par la méthode des carrés mobiles.

use crate::drawing::Path;
use crate::surface::Surface;
use glam::Vec2;
use std::collections::HashMap;

/// Contours fermés de la zone plus haute que `level`, bords du terrain
/// compris. Un contour tourne dans le sens direct, un trou à l'envers.
pub fn regions(surface: &Surface, level: f32) -> Vec<Path> {
    let (w, h) = (surface.grid.width as isize, surface.grid.height as isize);
    let data = &surface.grid.data;
    // Une bordure imaginaire, toujours trop basse, ferme les contours.
    let height = |x: isize, y: isize| {
        if x < 0 || y < 0 || x >= w || y >= h {
            f32::NEG_INFINITY
        } else {
            data[(y * w + x) as usize]
        }
    };
    // Chaque trait va d'une arête de la grille à une autre. Une arête a pour
    // numéro celui de son premier point, et sa direction.
    let edge = |x: isize, y: isize, up: bool| (((y + 1) * (w + 2) + x + 1) as u64) << 1 | up as u64;
    let mut next: HashMap<u64, u64> = HashMap::new();
    let mut starts = Vec::new();
    for y in -1..h {
        let (mut left_low, mut left_high) = (false, false);
        for x in -1..w {
            let (low, high) = (height(x + 1, y) >= level, height(x + 1, y + 1) >= level);
            let (a, b, c, d) = (left_low, low, high, left_high);
            (left_low, left_high) = (low, high);
            if a == b && b == c && c == d {
                continue;
            }
            let bottom = edge(x, y, false);
            let top = edge(x, y + 1, false);
            let left = edge(x, y, true);
            let right = edge(x + 1, y, true);
            let mut join = |from, to| {
                next.insert(from, to);
                starts.push(from);
            };
            // La zone haute reste à gauche du trait.
            match (a, b, c, d) {
                (true, false, false, false) => join(bottom, left),
                (false, true, false, false) => join(right, bottom),
                (false, false, true, false) => join(top, right),
                (false, false, false, true) => join(left, top),
                (false, true, true, true) => join(left, bottom),
                (true, false, true, true) => join(bottom, right),
                (true, true, false, true) => join(right, top),
                (true, true, true, false) => join(top, left),
                (true, true, false, false) => join(right, left),
                (false, true, true, false) => join(top, bottom),
                (false, false, true, true) => join(left, right),
                (true, false, false, true) => join(bottom, top),
                // Selle : le milieu décide si les deux coins se rejoignent.
                _ => {
                    let middle =
                        height(x, y) + height(x + 1, y) + height(x + 1, y + 1) + height(x, y + 1);
                    let joined = middle * 0.25 >= level;
                    match (a, joined) {
                        (true, true) => {
                            join(bottom, right);
                            join(top, left);
                        }
                        (true, false) => {
                            join(bottom, left);
                            join(top, right);
                        }
                        (false, true) => {
                            join(left, bottom);
                            join(right, top);
                        }
                        (false, false) => {
                            join(right, bottom);
                            join(left, top);
                        }
                    }
                }
            }
        }
    }

    let position = |edge: u64| {
        let (up, node) = (edge & 1 == 1, (edge >> 1) as isize);
        let (x, y) = (node % (w + 2) - 1, node / (w + 2) - 1);
        let (x2, y2) = if up { (x, y + 1) } else { (x + 1, y) };
        let (a, b) = (height(x, y), height(x2, y2));
        let (p, q) = (
            Vec2::new(x as f32, y as f32),
            Vec2::new(x2 as f32, y2 as f32),
        );
        let point = if a == f32::NEG_INFINITY {
            q
        } else if b == f32::NEG_INFINITY {
            p
        } else {
            p.lerp(q, ((level - a) / (b - a)).clamp(0.0, 1.0))
        };
        point * surface.step
    };
    let mut paths = Vec::new();
    for start in starts {
        let mut points: Vec<Vec2> = Vec::new();
        let mut at = start;
        while let Some(to) = next.remove(&at) {
            let p = position(at);
            if points.last() != Some(&p) {
                points.push(p);
            }
            at = to;
        }
        while points.len() > 1 && points.first() == points.last() {
            points.pop();
        }
        if points.len() >= 3 {
            paths.push(Path::closed(points));
        }
    }
    paths
}

/// Retire d'un contour fermé les parties qui longent le bord du terrain. Il
/// reste les courbes de niveau proprement dites.
pub fn without_edges(path: &Path, size: Vec2) -> Vec<Path> {
    let on_edge = |a: Vec2, b: Vec2| {
        (0..2).any(|k| {
            let same = |v: f32| (a[k] - v).abs() < 1e-3 && (b[k] - v).abs() < 1e-3;
            same(0.0) || same(size[k])
        })
    };
    let p = &path.points;
    let n = p.len();
    let Some(first) = (0..n).find(|&i| on_edge(p[i], p[(i + 1) % n])) else {
        return vec![path.clone()];
    };
    let mut out = Vec::new();
    let mut line: Vec<Vec2> = Vec::new();
    for i in (first + 1)..=(first + n) {
        let (a, b) = (p[i % n], p[(i + 1) % n]);
        if on_edge(a, b) {
            if line.len() > 1 {
                out.push(Path::open(std::mem::take(&mut line)));
            }
            line.clear();
        } else {
            if line.is_empty() {
                line.push(a);
            }
            line.push(b);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heightfield::Heightfield;

    fn surface(f: impl Fn(f32, f32) -> f32) -> Surface {
        let data = (0..101 * 81)
            .map(|i| f((i % 101) as f32, (i / 101) as f32))
            .collect();
        Surface::new(&Heightfield::from_data(101, 81, 1.0, data))
    }

    #[test]
    fn a_cone_gives_circles() {
        let s = surface(|x, y| 30.0 - (x - 50.0).hypot(y - 40.0));
        let paths = regions(&s, 10.0);
        assert_eq!(paths.len(), 1);
        for p in &paths[0].points {
            assert!((p.distance(Vec2::new(50.0, 40.0)) - 20.0).abs() < 0.05);
        }
        let area = std::f32::consts::PI * 400.0;
        assert!((paths[0].area() / area - 1.0).abs() < 0.01);
        assert_eq!(without_edges(&paths[0], s.size()), paths);
    }

    #[test]
    fn a_crater_has_a_hole() {
        let s = surface(|x, y| {
            let d = (x - 50.0).hypot(y - 40.0);
            10.0 - (d - 20.0).abs()
        });
        let mut areas: Vec<f32> = regions(&s, 5.0).iter().map(Path::area).collect();
        areas.sort_by(f32::total_cmp);
        assert_eq!(areas.len(), 2);
        assert!((areas[0] + std::f32::consts::PI * 225.0).abs() < 5.0);
        assert!((areas[1] - std::f32::consts::PI * 625.0).abs() < 5.0);
    }

    #[test]
    fn regions_are_closed_along_the_edges() {
        let s = surface(|x, _| x);
        let paths = regions(&s, 60.25);
        assert_eq!(paths.len(), 1);
        assert_eq!(
            paths[0].bounds(),
            (Vec2::new(60.25, 0.0), Vec2::new(100.0, 80.0))
        );
        assert!((paths[0].area() - 39.75 * 80.0).abs() < 0.1);
        let lines = without_edges(&paths[0], s.size());
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].closed);
        assert!((lines[0].length() - 80.0).abs() < 1e-3);
        // Tout le terrain au-dessus : le contour est le terrain lui-même.
        let whole = regions(&s, -1.0);
        assert!((whole[0].area() - 8000.0).abs() < 0.1);
        assert!(without_edges(&whole[0], s.size()).is_empty());
        assert!(regions(&s, 200.0).is_empty());
    }

    #[test]
    fn saddles_and_noise_give_clean_closed_loops() {
        let noise = crate::noise::Noise::new(3);
        let s = surface(|x, y| noise.at(Vec2::new(x, y) / 2.3));
        let paths = regions(&s, 0.05);
        assert!(paths.len() > 20);
        // L'aire des zones correspond à la part du terrain assez haute.
        let area: f32 = paths.iter().map(Path::area).sum();
        let high = (0..1000 * 800)
            .map(|i| Vec2::new((i % 1000) as f32 + 0.5, (i / 1000) as f32 + 0.5) * 0.1)
            .filter(|&p| s.at(p) >= 0.05)
            .count() as f32
            * 0.01;
        assert!((area / high - 1.0).abs() < 0.02, "{area} {high}");
    }
}
