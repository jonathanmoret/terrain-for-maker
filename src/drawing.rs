//! Dessins vectoriels en millimètres et fichiers SVG.

use glam::Vec2;
use std::io::{self, Write};

#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub points: Vec<Vec2>,
    pub closed: bool,
}

impl Path {
    pub fn closed(points: Vec<Vec2>) -> Self {
        Self {
            points,
            closed: true,
        }
    }

    pub fn open(points: Vec<Vec2>) -> Self {
        Self {
            points,
            closed: false,
        }
    }

    pub fn rectangle(size: Vec2) -> Self {
        Self::closed(vec![
            Vec2::ZERO,
            Vec2::new(size.x, 0.0),
            size,
            Vec2::new(0.0, size.y),
        ])
    }

    pub fn circle(center: Vec2, radius: f32) -> Self {
        const SIDES: usize = 48;
        Self::closed(
            (0..SIDES)
                .map(|i| i as f32 / SIDES as f32 * std::f32::consts::TAU)
                .map(|a| center + Vec2::from_angle(a) * radius)
                .collect(),
        )
    }

    pub fn length(&self) -> f32 {
        let open: f32 = self.points.windows(2).map(|p| p[0].distance(p[1])).sum();
        match (self.closed, self.points.first(), self.points.last()) {
            (true, Some(a), Some(b)) => open + a.distance(*b),
            _ => open,
        }
    }

    /// Aire entourée : positive dans le sens direct, négative pour un trou.
    pub fn area(&self) -> f32 {
        // Autour du premier point, pour garder toute la précision.
        let Some(&o) = self.points.first() else {
            return 0.0;
        };
        self.points
            .windows(2)
            .map(|p| (p[0] - o).perp_dot(p[1] - o) as f64)
            .sum::<f64>() as f32
            * 0.5
    }

    /// Coins opposés du rectangle qui contient tous les points.
    pub fn bounds(&self) -> (Vec2, Vec2) {
        self.points
            .iter()
            .fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), &p| {
                (lo.min(p), hi.max(p))
            })
    }

    pub fn translated(&self, by: Vec2) -> Self {
        Self {
            points: self.points.iter().map(|&p| p + by).collect(),
            closed: self.closed,
        }
    }

    /// Retire les points inutiles : la ligne reste à moins de `tolerance` de
    /// sa forme d'origine.
    pub fn simplified(&self, tolerance: f32) -> Self {
        let n = self.points.len();
        if n < 3 {
            return self.clone();
        }
        let mut points = self.points.clone();
        if self.closed {
            // Deux points éloignés servent de points fixes.
            let far = (0..n)
                .max_by(|&a, &b| {
                    let d = |i: usize| self.points[i].distance_squared(self.points[0]);
                    d(a).total_cmp(&d(b))
                })
                .unwrap_or(0);
            points.push(self.points[0]);
            let mut keep = vec![false; n + 1];
            keep[0] = true;
            keep[far] = true;
            keep[n] = true;
            reduce(&points, 0, far, tolerance, &mut keep);
            reduce(&points, far, n, tolerance, &mut keep);
            keep[n] = false;
            return Self::closed(kept(&points, &keep));
        }
        let mut keep = vec![false; n];
        keep[0] = true;
        keep[n - 1] = true;
        reduce(&points, 0, n - 1, tolerance, &mut keep);
        Self::open(kept(&points, &keep))
    }
}

fn kept(points: &[Vec2], keep: &[bool]) -> Vec<Vec2> {
    points
        .iter()
        .zip(keep)
        .filter_map(|(&p, &k)| k.then_some(p))
        .collect()
}

/// Algorithme de Douglas-Peucker entre deux points gardés.
fn reduce(points: &[Vec2], a: usize, b: usize, tolerance: f32, keep: &mut [bool]) {
    let mut stack = vec![(a, b)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (p, v) = (points[a], points[b] - points[a]);
        let length2 = v.length_squared();
        let distance = |q: Vec2| {
            let t = if length2 > 0.0 {
                ((q - p).dot(v) / length2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            q.distance_squared(p + v * t)
        };
        let (worst, d) = (a + 1..b)
            .map(|i| (i, distance(points[i])))
            .max_by(|x, y| x.1.total_cmp(&y.1))
            .unwrap_or((a, 0.0));
        if d > tolerance * tolerance {
            keep[worst] = true;
            stack.push((a, worst));
            stack.push((worst, b));
        }
    }
}

/// Coupe une ligne au bord d'un rectangle posé à l'origine.
pub fn clip(points: &[Vec2], size: Vec2) -> Vec<Vec<Vec2>> {
    let mut out: Vec<Vec<Vec2>> = Vec::new();
    let mut open = false;
    for pair in points.windows(2) {
        let (a, v) = (pair[0], pair[1] - pair[0]);
        let (mut near, mut far) = (0.0f32, 1.0f32);
        for k in 0..2 {
            if v[k].abs() < 1e-9 {
                if a[k] < 0.0 || a[k] > size[k] {
                    far = -1.0;
                }
                continue;
            }
            let (s, t) = (-a[k] / v[k], (size[k] - a[k]) / v[k]);
            near = near.max(s.min(t));
            far = far.min(s.max(t));
        }
        if near >= far {
            open = false;
            continue;
        }
        let at = |t: f32| (a + v * t).clamp(Vec2::ZERO, size);
        match out.last_mut() {
            Some(line) if open => line.push(at(far)),
            _ => out.push(vec![at(near), at(far)]),
        }
        open = far >= 1.0;
    }
    out
}

/// Ce que la machine doit faire d'un trait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Engrave,
    Cut,
}

impl Ink {
    /// Couleur du trait : les logiciels de laser règlent la puissance par
    /// couleur.
    pub fn color(self) -> &'static str {
        match self {
            Ink::Engrave => "#0000ff",
            Ink::Cut => "#ff0000",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Ink::Engrave => "Gravure",
            Ink::Cut => "Découpe",
        }
    }
}

/// Une planche. L'origine est en bas à gauche, l'axe Y monte.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawing {
    pub size: Vec2,
    pub paths: Vec<(Ink, Path)>,
}

impl Drawing {
    /// Écrit le SVG à l'échelle 1, en millimètres. La gravure vient avant la
    /// découpe : la pièce tient encore dans la plaque quand on la grave.
    pub fn write_svg(&self, out: &mut impl Write) -> io::Result<()> {
        let (w, h) = (decimal(self.size.x), decimal(self.size.y));
        writeln!(
            out,
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" width="{w}mm" height="{h}mm" viewBox="0 0 {w} {h}">"#
        )?;
        for ink in [Ink::Engrave, Ink::Cut] {
            let mut paths = self.paths.iter().filter(|p| p.0 == ink).peekable();
            if paths.peek().is_none() {
                continue;
            }
            writeln!(
                out,
                r#"<g inkscape:groupmode="layer" inkscape:label="{}" fill="none" stroke="{}" stroke-width="0.1" stroke-linejoin="round">"#,
                ink.label(),
                ink.color()
            )?;
            for (_, path) in paths {
                write!(out, r#"<path d=""#)?;
                for (i, p) in path.points.iter().enumerate() {
                    let command = if i == 0 { "M" } else { " " };
                    write!(
                        out,
                        "{command}{},{}",
                        decimal(p.x),
                        decimal(self.size.y - p.y)
                    )?;
                }
                writeln!(out, r#"{}"/>"#, if path.closed { "Z" } else { "" })?;
            }
            writeln!(out, "</g>")?;
        }
        writeln!(out, "</svg>")?;
        out.flush()
    }

    pub fn length(&self, ink: Ink) -> f32 {
        self.paths
            .iter()
            .filter(|p| p.0 == ink)
            .map(|p| p.1.length())
            .sum()
    }
}

/// Nombre au millième, sans zéros inutiles.
fn decimal(v: f32) -> String {
    let text = format!("{v:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0" } else { text }.to_owned()
}

/// Chiffres en traits simples, dans une case de 4 de large et 6 de haut.
const DIGITS: [&[&[(f32, f32)]]; 10] = [
    &[&[
        (1., 0.),
        (0., 1.),
        (0., 5.),
        (1., 6.),
        (3., 6.),
        (4., 5.),
        (4., 1.),
        (3., 0.),
        (1., 0.),
    ]],
    &[&[(1., 4.5), (2.5, 6.), (2.5, 0.)]],
    &[&[
        (0., 5.),
        (1., 6.),
        (3., 6.),
        (4., 5.),
        (4., 4.),
        (0., 0.),
        (4., 0.),
    ]],
    &[&[
        (0., 6.),
        (4., 6.),
        (2., 3.5),
        (3., 3.5),
        (4., 2.5),
        (4., 1.),
        (3., 0.),
        (1., 0.),
        (0., 1.),
    ]],
    &[&[(3., 0.), (3., 6.), (0., 2.), (4., 2.)]],
    &[&[
        (4., 6.),
        (0., 6.),
        (0., 3.5),
        (3., 3.5),
        (4., 2.5),
        (4., 1.),
        (3., 0.),
        (0., 0.),
    ]],
    &[&[
        (3.5, 6.),
        (2., 6.),
        (0., 3.5),
        (0., 1.),
        (1., 0.),
        (3., 0.),
        (4., 1.),
        (4., 2.5),
        (3., 3.5),
        (0., 3.5),
    ]],
    &[&[(0., 6.), (4., 6.), (1.5, 0.)]],
    &[
        &[
            (1., 3.2),
            (0., 4.2),
            (0., 5.),
            (1., 6.),
            (3., 6.),
            (4., 5.),
            (4., 4.2),
            (3., 3.2),
        ],
        &[
            (1., 3.2),
            (3., 3.2),
            (4., 2.2),
            (4., 1.),
            (3., 0.),
            (1., 0.),
            (0., 1.),
            (0., 2.2),
            (1., 3.2),
        ],
    ],
    &[&[
        (0.5, 0.),
        (2., 0.),
        (4., 2.5),
        (4., 5.),
        (3., 6.),
        (1., 6.),
        (0., 5.),
        (0., 3.5),
        (1., 2.5),
        (4., 2.5),
    ]],
];

/// Largeur d'un nombre écrit sur une hauteur de 1.
pub fn number_width(value: usize) -> f32 {
    (value.to_string().len() as f32 * 5.5 - 1.5) / 6.0
}

/// Nombre en traits simples, centré sur un point. Un soulignement évite de
/// lire 6 à la place de 9.
pub fn number_paths(value: usize, center: Vec2, height: f32) -> Vec<Path> {
    let text = value.to_string();
    let scale = height / 6.0;
    let origin = center - Vec2::new(number_width(value) * height, height) * 0.5;
    let mut paths = Vec::new();
    for (i, digit) in text.bytes().enumerate() {
        for stroke in DIGITS[(digit - b'0') as usize] {
            let place = |&(x, y): &(f32, f32)| origin + Vec2::new(x + i as f32 * 5.5, y) * scale;
            paths.push(Path::open(stroke.iter().map(place).collect()));
        }
    }
    let turnable = text.bytes().all(|b| b"01689".contains(&b));
    if turnable && text.bytes().any(|b| b"69".contains(&b)) {
        let y = -1.2 * scale;
        let width = number_width(value) * height;
        paths.push(Path::open(vec![
            origin + Vec2::new(0.0, y),
            origin + Vec2::new(width, y),
        ]));
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simplifying_keeps_the_shape_within_the_tolerance() {
        let circle = Path::closed(
            (0..5000)
                .map(|i| Vec2::from_angle(i as f32 / 5000.0 * std::f32::consts::TAU) * 50.0)
                .collect(),
        );
        let light = circle.simplified(0.02);
        assert!(light.points.len() < 200, "{}", light.points.len());
        assert!((light.area() / circle.area() - 1.0).abs() < 1e-3);
        let line = Path::open((0..100).map(|i| Vec2::splat(i as f32)).collect());
        assert_eq!(line.simplified(0.01).points.len(), 2);
    }

    #[test]
    fn a_line_is_cut_at_the_edges() {
        let size = Vec2::new(10.0, 10.0);
        let line = [
            (-5.0, 5.0),
            (5.0, 5.0),
            (5.0, 15.0),
            (8.0, 15.0),
            (8.0, 5.0),
        ];
        let line: Vec<Vec2> = line.map(Vec2::from).to_vec();
        let parts = clip(&line, size);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].first(), Some(&Vec2::new(0.0, 5.0)));
        assert_eq!(parts[0].last(), Some(&Vec2::new(5.0, 10.0)));
        assert_eq!(parts[1], vec![Vec2::new(8.0, 10.0), Vec2::new(8.0, 5.0)]);
        assert!(clip(&[Vec2::splat(-3.0), Vec2::new(-3.0, 20.0)], size).is_empty());
    }

    #[test]
    fn the_svg_is_in_millimetres_with_the_engraving_first() {
        let drawing = Drawing {
            size: Vec2::new(200.0, 100.5),
            paths: vec![
                (Ink::Cut, Path::rectangle(Vec2::new(10.0, 20.0))),
                (
                    Ink::Engrave,
                    Path::open(vec![Vec2::ZERO, Vec2::new(1.25, 100.5)]),
                ),
            ],
        };
        let mut out = Vec::new();
        drawing.write_svg(&mut out).unwrap();
        let svg = String::from_utf8(out).unwrap();
        assert!(svg.contains(r#"width="200mm" height="100.5mm" viewBox="0 0 200 100.5""#));
        assert!(svg.contains(r#"d="M0,100.5 1.25,0""#), "{svg}");
        assert!(svg.contains(r#"d="M0,100.5 10,100.5 10,80.5 0,80.5Z""#));
        assert!(svg.find("#0000ff").unwrap() < svg.find("#ff0000").unwrap());
        assert_eq!(drawing.length(Ink::Cut), 60.0);
    }

    #[test]
    fn numbers_fit_their_box() {
        for value in [1, 6, 45, 123] {
            let center = Vec2::new(30.0, 20.0);
            let half = Vec2::new(number_width(value) * 5.0, 5.0) * 0.5;
            for path in number_paths(value, center, 5.0) {
                let (lo, hi) = path.bounds();
                assert!(lo.x >= center.x - half.x - 1e-3 && hi.x <= center.x + half.x + 1e-3);
                assert!(lo.y >= center.y - half.y - 1.01 && hi.y <= center.y + half.y + 1e-3);
            }
        }
    }
}
