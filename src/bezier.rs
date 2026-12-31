//! Courbes de Bézier : des points d'ancrage reliés par des cubiques, et la
//! distance d'un endroit du plan à la courbe.

use glam::Vec2;
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

/// Écart entre la courbe et les segments qui servent à la chercher. La distance
/// est ensuite affinée sur la courbe elle-même.
const FLATNESS_MM: f32 = 0.05;
const MAX_PIECES: f32 = 256.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Before,
    After,
}

/// Point d'ancrage. Ses deux poignées sont mesurées depuis lui ; une poignée
/// nulle fait partir la courbe tout droit.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub at: [f32; 2],
    pub before: [f32; 2],
    pub after: [f32; 2],
}

impl Node {
    /// Un angle, sans poignées.
    pub fn corner(at: Vec2) -> Self {
        Self {
            at: at.into(),
            before: [0.0; 2],
            after: [0.0; 2],
        }
    }

    pub fn at(&self) -> Vec2 {
        self.at.into()
    }

    pub fn handle(&self, side: Side) -> Vec2 {
        match side {
            Side::Before => self.before.into(),
            Side::After => self.after.into(),
        }
    }

    /// Bout d'une poignée sur le plan.
    pub fn tip(&self, side: Side) -> Vec2 {
        self.at() + self.handle(side)
    }

    /// Place deux poignées opposées et de même longueur.
    pub fn pull(&mut self, after: Vec2) {
        self.before = (-after).into();
        self.after = after.into();
    }

    /// Déplace une poignée. Si le point était lisse, l'autre poignée tourne
    /// avec elle, sauf si `free`.
    pub fn set_handle(&mut self, side: Side, value: Vec2, free: bool) {
        let smooth = self.is_smooth();
        let (moved, other) = match side {
            Side::Before => (&mut self.before, &mut self.after),
            Side::After => (&mut self.after, &mut self.before),
        };
        *moved = value.into();
        if smooth
            && !free
            && let Some(direction) = value.try_normalize()
        {
            *other = (-direction * Vec2::from(*other).length()).into();
        }
    }

    /// Les deux poignées sont dans le prolongement l'une de l'autre.
    pub fn is_smooth(&self) -> bool {
        let (a, b) = (self.handle(Side::Before), self.handle(Side::After));
        let size = a.length() * b.length();
        size > 1e-6 && a.dot(b) < 0.0 && a.perp_dot(b).abs() < 1e-2 * size
    }

    fn is_valid(&self) -> bool {
        [self.at, self.before, self.after]
            .into_iter()
            .flatten()
            .all(|v| v.is_finite() && v.abs() < 1e5)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bezier {
    pub nodes: Vec<Node>,
    /// Le dernier point rejoint le premier.
    pub closed: bool,
}

impl Bezier {
    pub fn is_valid(&self) -> bool {
        self.nodes.len() >= 2 && self.nodes.iter().all(Node::is_valid)
    }

    /// Rectangle qui contient toute la courbe.
    pub fn bounds(&self) -> (Vec2, Vec2) {
        let points = self.cubics();
        let points = points.iter().flatten();
        points.fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), &p| {
            (lo.min(p), hi.max(p))
        })
    }

    /// Direction du premier au dernier point d'une courbe ouverte. Vide s'ils
    /// sont au même endroit.
    pub fn axis(&self) -> Option<Vec2> {
        if self.closed {
            return None;
        }
        let (first, last) = (self.nodes.first()?.at(), self.nodes.last()?.at());
        (first.distance(last) > 1e-2).then(|| (last - first).normalize())
    }

    /// Une cubique entre deux points d'ancrage qui se suivent.
    fn cubics(&self) -> Vec<[Vec2; 4]> {
        let n = self.nodes.len();
        let count = if self.closed { n } else { n.saturating_sub(1) };
        (0..count)
            .map(|i| cubic(&self.nodes[i], &self.nodes[(i + 1) % n]))
            .collect()
    }

    /// Points à relier pour dessiner la courbe.
    pub fn flatten(&self) -> Vec<Vec2> {
        self.cubics().into_iter().flat_map(flatten).collect()
    }

    /// Points d'ancrage avant et après le point `i`.
    fn neighbors(&self, i: usize) -> (Option<&Node>, Option<&Node>) {
        let n = self.nodes.len();
        let wrap = |on: bool, k: usize| on.then(|| &self.nodes[k % n]);
        (
            wrap(self.closed || i > 0, i + n - 1),
            wrap(self.closed || i + 1 < n, i + 1),
        )
    }

    /// La poignée agit sur la courbe : aux deux bouts d'une courbe ouverte,
    /// une seule compte.
    pub fn uses(&self, i: usize, side: Side) -> bool {
        let (before, after) = self.neighbors(i);
        match side {
            Side::Before => before.is_some(),
            Side::After => after.is_some(),
        }
    }

    /// Oriente les poignées d'un point d'après ses voisins.
    pub fn smooth(&mut self, i: usize) {
        let at = self.nodes[i].at();
        let (before, after) = match self.neighbors(i) {
            (Some(a), Some(b)) => {
                let along = (b.at() - a.at()).normalize_or_zero();
                (
                    -along * at.distance(a.at()) / 3.0,
                    along * at.distance(b.at()) / 3.0,
                )
            }
            // Un bout part vers la poignée de son voisin.
            (None, Some(b)) => {
                let after = (b.tip(Side::Before) - at) * 0.4;
                (-after, after)
            }
            (Some(a), None) => {
                let before = (a.tip(Side::After) - at) * 0.4;
                (before, -before)
            }
            (None, None) => return,
        };
        self.nodes[i].before = before.into();
        self.nodes[i].after = after.into();
    }

    pub fn smooth_all(&mut self) {
        let n = self.nodes.len();
        // Les bouts dépendent des poignées de leurs voisins.
        for i in (1..n.saturating_sub(1)).chain([0, n - 1]) {
            self.smooth(i);
        }
    }

    /// Ajoute un point d'ancrage sur la courbe, sans la déformer. Renvoie son
    /// numéro.
    pub fn insert(&mut self, place: Place) -> usize {
        let n = self.nodes.len();
        let (i, t) = (place.cubic, place.t);
        let [a, b, c, d] = cubic(&self.nodes[i], &self.nodes[(i + 1) % n]);
        let (ab, bc, cd) = (a.lerp(b, t), b.lerp(c, t), c.lerp(d, t));
        let (abc, bcd) = (ab.lerp(bc, t), bc.lerp(cd, t));
        let at = abc.lerp(bcd, t);
        self.nodes[i].after = (ab - a).into();
        self.nodes[(i + 1) % n].before = (cd - d).into();
        let node = Node {
            at: at.into(),
            before: (abc - at).into(),
            after: (bcd - at).into(),
        };
        self.nodes.insert(i + 1, node);
        i + 1
    }
}

/// Cubique qui relie deux points d'ancrage.
pub fn cubic(from: &Node, to: &Node) -> [Vec2; 4] {
    [
        from.at(),
        from.tip(Side::After),
        to.tip(Side::Before),
        to.at(),
    ]
}

/// Nombre de segments qui suivent la cubique d'assez près.
fn pieces([a, b, c, d]: [Vec2; 4]) -> usize {
    let bend = (a - 2.0 * b + c).length().max((b - 2.0 * c + d).length());
    (0.75 * bend / FLATNESS_MM)
        .sqrt()
        .ceil()
        .clamp(1.0, MAX_PIECES) as usize
}

fn position([a, b, c, d]: [Vec2; 4], t: f32) -> Vec2 {
    let s = 1.0 - t;
    a * (s * s * s) + b * (3.0 * s * s * t) + c * (3.0 * s * t * t) + d * (t * t * t)
}

/// Direction de la cubique, d'autant plus longue qu'elle avance vite.
fn speed([a, b, c, d]: [Vec2; 4], t: f32) -> Vec2 {
    let s = 1.0 - t;
    3.0 * ((b - a) * (s * s) + (c - b) * (2.0 * s * t) + (d - c) * (t * t))
}

/// Points à relier pour dessiner une cubique, les deux bouts compris.
pub fn flatten(cubic: [Vec2; 4]) -> impl Iterator<Item = Vec2> {
    let n = pieces(cubic);
    (0..=n).map(move |i| position(cubic, i as f32 / n as f32))
}

/// Endroit de la courbe.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    cubic: usize,
    t: f32,
    pub distance: f32,
}

struct Piece {
    a: Vec2,
    b: Vec2,
    /// Du début à la fin, divisé par le carré de la longueur.
    along: Vec2,
    cubic: usize,
    from: f32,
    to: f32,
}

impl Piece {
    /// Avancée le long du segment, de 0 à 1, et distance au carré.
    fn project(&self, p: Vec2) -> (f32, f32) {
        let u = (p - self.a).dot(self.along).clamp(0.0, 1.0);
        (u, p.distance_squared(self.a + (self.b - self.a) * u))
    }
}

/// Découpe des cubiques en segments qui les suivent d'assez près.
fn split(cubics: &[[Vec2; 4]]) -> Vec<Piece> {
    let mut segments = Vec::new();
    for (cubic, &c) in cubics.iter().enumerate() {
        let n = pieces(c) as f32;
        let points: Vec<Vec2> = flatten(c).collect();
        segments.extend(points.windows(2).enumerate().map(|(i, pair)| Piece {
            a: pair[0],
            b: pair[1],
            along: (pair[1] - pair[0]) / pair[0].distance_squared(pair[1]).max(1e-12),
            cubic,
            from: i as f32 / n,
            to: (i + 1) as f32 / n,
        }));
    }
    segments
}

/// Une courbe prête pour de nombreux calculs de distance.
pub struct Path {
    cubics: Vec<[Vec2; 4]>,
    pieces: Vec<Piece>,
    /// Arbre binaire de rectangles autour des segments, la racine en 1.
    boxes: Vec<(Vec2, Vec2)>,
    closed: bool,
}

impl Path {
    /// La courbe doit être valide.
    pub fn new(bezier: &Bezier) -> Self {
        let cubics = bezier.cubics();
        let segments = split(&cubics);
        let leaves = segments.len().next_power_of_two();
        // Une feuille vide est infiniment loin.
        let mut boxes = vec![(Vec2::INFINITY, Vec2::NEG_INFINITY); 2 * leaves];
        for (b, s) in boxes[leaves..].iter_mut().zip(&segments) {
            *b = (s.a.min(s.b), s.a.max(s.b));
        }
        for i in (1..leaves).rev() {
            let (a, b) = (boxes[2 * i], boxes[2 * i + 1]);
            boxes[i] = (a.0.min(b.0), a.1.max(b.1));
        }
        Self {
            cubics,
            pieces: segments,
            boxes,
            closed: bezier.closed,
        }
    }

    /// Endroit de la courbe le plus proche de `p`, à moins de `limit`, à
    /// [`FLATNESS_MM`] près.
    pub fn nearest(&self, p: Vec2, limit: f32) -> Option<Place> {
        let leaves = self.boxes.len() / 2;
        let away = |i: usize| self.box_distance2(i, p);
        let (mut best, mut found) = (limit * limit, None);
        // Une branche en attente par niveau suffit.
        let mut stack = [(0usize, 0.0f32); usize::BITS as usize];
        let mut depth = 1;
        stack[0] = (1, away(1));
        while depth > 0 {
            depth -= 1;
            let (i, d) = stack[depth];
            if d >= best {
                continue;
            }
            if i >= leaves {
                let (u, d) = self.pieces[i - leaves].project(p);
                if d < best {
                    (best, found) = (d, Some((i - leaves, u)));
                }
                continue;
            }
            let (a, b) = ((2 * i, away(2 * i)), (2 * i + 1, away(2 * i + 1)));
            // La plus proche passe d'abord.
            let (first, second) = if a.1 <= b.1 { (a, b) } else { (b, a) };
            for branch in [second, first] {
                if branch.1 < best {
                    stack[depth] = branch;
                    depth += 1;
                }
            }
        }
        let (index, u) = found?;
        Some(self.refine(p, index, u))
    }

    /// Distance au carré jusqu'au rectangle `i` de l'arbre.
    fn box_distance2(&self, i: usize, p: Vec2) -> f32 {
        let (lo, hi) = self.boxes[i];
        (lo - p).max(p - hi).max(Vec2::ZERO).length_squared()
    }

    /// Ajoute à `out` les segments qui peuvent être les plus proches d'un point
    /// du disque, à moins de `limit`.
    pub fn candidates(&self, center: Vec2, radius: f32, limit: f32, out: &mut Vec<u32>) {
        let Some(place) = self.nearest(center, limit + radius + FLATNESS_MM) else {
            return;
        };
        // Dans le disque, la distance varie d'au plus un rayon.
        let far = place.distance + 2.0 * (radius + FLATNESS_MM);
        self.collect(1, center, far * far, out);
    }

    fn collect(&self, i: usize, p: Vec2, far2: f32, out: &mut Vec<u32>) {
        if self.box_distance2(i, p) > far2 {
            return;
        }
        let leaves = self.boxes.len() / 2;
        if i < leaves {
            self.collect(2 * i, p, far2, out);
            self.collect(2 * i + 1, p, far2, out);
        } else if self.pieces[i - leaves].project(p).1 <= far2 {
            out.push((i - leaves) as u32);
        }
    }

    /// Distance à la courbe, cherchée parmi ces seuls segments.
    pub fn distance_among(&self, candidates: &[u32], p: Vec2) -> f32 {
        let (mut nearest, mut found) = (f32::INFINITY, None);
        for &i in candidates {
            let (u, d) = self.pieces[i as usize].project(p);
            if d < nearest {
                (nearest, found) = (d, Some((i as usize, u)));
            }
        }
        let Some((first, u)) = found else {
            return f32::INFINITY;
        };
        let place = self.refine(p, first, u);
        let mut best = place.distance;
        // Une autre partie de la courbe peut être à peine plus proche que ses
        // segments ne le disent. Les voisins mènent au même endroit, sauf de
        // l'autre côté d'un point d'ancrage.
        let far = best + FLATNESS_MM;
        for i in candidates.iter().map(|&i| i as usize) {
            let same = i.abs_diff(first) <= 2 && self.pieces[i].cubic == place.cubic;
            if !same {
                let (u, d) = self.pieces[i].project(p);
                if d < far * far {
                    best = best.min(self.refine(p, i, u).distance);
                }
            }
        }
        best
    }

    /// Passe du segment à la vraie courbe, par la méthode de Newton. Sans cela,
    /// les segments se verraient comme des facettes dans une onde.
    fn refine(&self, p: Vec2, index: usize, u: f32) -> Place {
        let piece = &self.pieces[index];
        let [a, b, c, d] = self.cubics[piece.cubic];
        let (e, f, g) = (b - a, c - b, d - c);
        let mut t = piece.from + (piece.to - piece.from) * u;
        let mut place = Place {
            cubic: piece.cubic,
            t,
            distance: position([a, b, c, d], t).distance(p),
        };
        for _ in 0..2 {
            let s = 1.0 - t;
            let away = position([a, b, c, d], t) - p;
            let speed = speed([a, b, c, d], t);
            let turn = 6.0 * ((f - e) * s + (g - f) * t);
            let slope = speed.length_squared() + away.dot(turn);
            if slope <= 1e-9 {
                break;
            }
            t = (t - away.dot(speed) / slope).clamp(0.0, 1.0);
            let distance = position([a, b, c, d], t).distance(p);
            if distance < place.distance {
                (place.t, place.distance) = (t, distance);
            }
        }
        place
    }

    /// Ligne à cette distance de la courbe, de chaque côté.
    pub fn outline(&self, reach: f32) -> Vec<Vec<Vec2>> {
        const STEP: f32 = PI / 32.0;
        // Début, fin et direction de chaque segment.
        let there: Vec<[Vec2; 3]> = self
            .pieces
            .iter()
            .filter_map(|s| Some([s.a, s.b, (s.b - s.a).try_normalize()?]))
            .collect();
        // Un tour complet longe un côté, puis revient par l'autre.
        let back = there.iter().rev().map(|&[a, b, v]| [b, a, -v]);
        let tours = if self.closed {
            vec![there.clone(), back.collect()]
        } else {
            vec![there.iter().copied().chain(back).collect()]
        };
        let mut lines = Vec::new();
        for tour in tours {
            let mut line = Vec::new();
            let mut add = |q: Vec2, line: &mut Vec<Vec2>| {
                // Ce côté peut passer trop près d'une autre partie de la courbe.
                if self.nearest(q, reach * 0.999 - 2.0 * FLATNESS_MM).is_none() {
                    line.push(q);
                } else if line.len() > 1 {
                    lines.push(std::mem::take(line));
                } else {
                    line.clear();
                }
            };
            for (i, &[start, end, v]) in tour.iter().enumerate() {
                let [_, _, w] = tour[(i + 1) % tour.len()];
                // Assez de points pour s'arrêter près d'un croisement.
                let steps = start.distance(end).ceil().max(1.0);
                for k in 0..=steps as usize {
                    let p = start.lerp(end, k as f32 / steps);
                    add(p + v.perp() * reach, &mut line);
                }
                // Le tour laisse la courbe à sa droite : un virage à droite,
                // comme le demi-tour d'un bout, s'arrondit.
                let mut turn = v.angle_to(w);
                if turn > PI - 1e-3 {
                    turn -= TAU;
                }
                let parts = (-turn / STEP).ceil();
                for k in 1..parts.max(1.0) as usize {
                    let angle = Vec2::from_angle(turn * k as f32 / parts);
                    add(end + angle.rotate(v.perp()) * reach, &mut line);
                }
            }
            if let Some([start, _, v]) = tour.first() {
                add(*start + v.perp() * reach, &mut line);
            }
            if line.len() > 1 {
                lines.push(line);
            }
        }
        lines
    }
}

/// Une courbe ouverte qui se déplace sans se déformer, à la perpendiculaire de
/// l'axe entre son premier et son dernier point.
pub struct Sweep {
    start: Vec2,
    axis: Vec2,
    /// Cubiques vues depuis l'axe : X le long de l'axe, Y en travers.
    cubics: Vec<[Vec2; 4]>,
    pieces: Vec<Piece>,
    spans: Vec<Span>,
    /// Segments présents dans chaque tranche de l'axe.
    slices: Vec<Vec<u32>>,
    slices_per_mm: f32,
    /// Endroits extrêmes le long de l'axe, et pente de la suite de la courbe.
    ends: [(Vec2, f32); 2],
}

/// Un segment vu depuis l'axe.
struct Span {
    low: f32,
    high: f32,
    /// Hauteur en travers de l'axe, de `low` à `high`, par un polynôme. Vide là
    /// où la courbe est trop raide pour cela.
    fit: Option<[f32; 4]>,
}

impl Span {
    fn new(piece: &Piece, cubic: [Vec2; 4]) -> Self {
        // Du bout le plus bas le long de l'axe au plus haut.
        let mut ends = [(piece.a, piece.from), (piece.b, piece.to)];
        if piece.b.x < piece.a.x {
            ends.reverse();
        }
        let [(a, from), (b, to)] = ends;
        let wide = b.x - a.x;
        let slope = |t| {
            let v = speed(cubic, t);
            v.y / v.x * wide
        };
        let (m, n) = (slope(from), slope(to));
        let rise = b.y - a.y;
        // Près d'un demi-tour, les pentes s'emballent.
        let gentle = |v: f32| (v - rise).abs() <= 0.2 * wide;
        Self {
            low: a.x,
            high: b.x,
            fit: (wide > 1e-3 && gentle(m) && gentle(n)).then_some([
                a.y,
                m,
                3.0 * rise - 2.0 * m - n,
                m + n - 2.0 * rise,
            ]),
        }
    }
}

/// Pente la plus raide d'une courbe prolongée au-delà de ses bouts.
const MAX_SLOPE: f32 = 1.0;

impl Sweep {
    /// Vide si la courbe n'a pas d'axe.
    pub fn new(bezier: &Bezier) -> Option<Self> {
        let axis = bezier.axis()?;
        let start = bezier.nodes[0].at();
        let cubics: Vec<[Vec2; 4]> = bezier
            .cubics()
            .into_iter()
            .map(|c| c.map(|p| turn(p - start, axis)))
            .collect();
        let pieces = split(&cubics);
        let points = || pieces.iter().flat_map(|s| [s.a, s.b]);
        let low = points().reduce(|a, b| if b.x < a.x { b } else { a })?;
        let high = points().reduce(|a, b| if b.x > a.x { b } else { a })?;
        // Un bout se prolonge tout droit. Si la courbe le dépasse avant de
        // revenir, elle continue le long de l'axe.
        let (first, last) = (cubics[0], cubics[cubics.len() - 1]);
        let slope = |extreme: Vec2, [a, b, c, d]: [Vec2; 4]| {
            let away = [b, c, d].into_iter().find(|p| p.distance(a) > 1e-3);
            match away {
                Some(p) if extreme == a => {
                    let v = p - a;
                    (v.y / v.x.abs().max(1e-6)).clamp(-MAX_SLOPE, MAX_SLOPE) * v.x.signum()
                }
                _ => 0.0,
            }
        };
        let [a, b, c, d] = last;
        let ends = [(low, slope(low, first)), (high, slope(high, [d, c, b, a]))];
        let count = pieces.len();
        let slices_per_mm = count as f32 / (high.x - low.x).max(1e-3);
        let mut slices = vec![Vec::new(); count];
        for (i, s) in pieces.iter().enumerate() {
            let slice = |x: f32| (((x - low.x) * slices_per_mm) as usize).min(count - 1);
            for list in &mut slices[slice(s.a.x.min(s.b.x))..=slice(s.a.x.max(s.b.x))] {
                list.push(i as u32);
            }
        }
        let spans = pieces
            .iter()
            .map(|s| Span::new(s, cubics[s.cubic]))
            .collect();
        Some(Self {
            start,
            axis,
            cubics,
            pieces,
            spans,
            slices,
            slices_per_mm,
            ends,
        })
    }

    /// Distance entre `p` et la courbe, mesurée en travers de l'axe. Si la
    /// courbe revient sur ses pas, son passage le plus proche compte.
    pub fn distance(&self, p: Vec2) -> f32 {
        let q = turn(p - self.start, self.axis);
        let [(low, before), (high, after)] = self.ends;
        if q.x <= low.x {
            return (q.y - low.y - before * (q.x - low.x)).abs();
        }
        if q.x >= high.x {
            return (q.y - high.y - after * (q.x - high.x)).abs();
        }
        let slice = ((q.x - low.x) * self.slices_per_mm) as usize;
        self.slices[slice.min(self.slices.len() - 1)]
            .iter()
            .map(|&i| (i as usize, &self.spans[i as usize]))
            .filter(|(_, s)| s.low <= q.x && q.x <= s.high)
            .map(|(i, s)| {
                let y = match s.fit {
                    Some([a, b, c, d]) => {
                        let u = (q.x - s.low) / (s.high - s.low);
                        a + u * (b + u * (c + u * d))
                    }
                    None => self.height(&self.pieces[i], q.x),
                };
                (q.y - y).abs()
            })
            .fold(f32::INFINITY, f32::min)
    }

    /// Place en travers de l'axe de la vraie courbe, dans un segment raide.
    fn height(&self, piece: &Piece, x: f32) -> f32 {
        let [a, b, c, d] = self.cubics[piece.cubic];
        let wide = piece.b.x - piece.a.x;
        if wide.abs() < 1e-5 {
            return piece.a.y;
        }
        let mut t = piece.from + (piece.to - piece.from) * (x - piece.a.x) / wide;
        for _ in 0..3 {
            let speed = speed([a, b, c, d], t).x;
            if speed.abs() < 1e-3 {
                break;
            }
            let miss = position([a, b, c, d], t).x - x;
            t = (t - miss / speed).clamp(piece.from, piece.to);
        }
        position([a, b, c, d], t).y
    }

    /// Une distance que `distance` ne dépasse pas dans ce rectangle.
    pub fn farthest(&self, lo: Vec2, hi: Vec2) -> f32 {
        let corners = [lo, hi, Vec2::new(lo.x, hi.y), Vec2::new(hi.x, lo.y)];
        let corners = corners.map(|p| turn(p - self.start, self.axis));
        let points = self.cubics.iter().flatten();
        let curve = points.fold(0.0f32, |m, p| m.max(p.y.abs()));
        let across = corners.iter().fold(0.0f32, |m, q| m.max(q.y.abs()));
        let beyond = self.ends.map(|(end, slope)| {
            let along = corners.iter().map(|q| (q.x - end.x).abs());
            along.fold(0.0, f32::max) * slope.abs()
        });
        across + curve + beyond[0].max(beyond[1])
    }

    /// La courbe à cette distance, de chaque côté.
    pub fn outline(&self, reach: f32) -> Vec<Vec<Vec2>> {
        let path = |side: f32| {
            let points = self.cubics.iter().copied().flat_map(flatten);
            points
                .map(|q| {
                    let q = q + Vec2::new(0.0, side * reach);
                    self.start + self.axis * q.x + self.axis.perp() * q.y
                })
                .collect()
        };
        vec![path(1.0), path(-1.0)]
    }
}

/// Coordonnées de `v` le long de l'axe, puis en travers.
fn turn(v: Vec2, axis: Vec2) -> Vec2 {
    Vec2::new(v.dot(axis), v.dot(axis.perp()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(at: [f32; 2], before: [f32; 2], after: [f32; 2]) -> Node {
        Node { at, before, after }
    }

    /// Un S, puis un angle.
    fn sample(closed: bool) -> Bezier {
        Bezier {
            nodes: vec![
                node([20.0, 20.0], [0.0, 0.0], [30.0, 0.0]),
                node([50.0, 60.0], [-30.0, 0.0], [20.0, 0.0]),
                node([80.0, 30.0], [0.0, 25.0], [0.0, 0.0]),
                node([95.0, 80.0], [0.0, 0.0], [-10.0, 15.0]),
            ],
            closed,
        }
    }

    /// Distance trouvée en essayant toute la courbe.
    fn slow_distance(bezier: &Bezier, p: Vec2) -> f32 {
        bezier
            .cubics()
            .into_iter()
            .flat_map(|c| (0..=4000).map(move |i| position(c, i as f32 / 4000.0)))
            .map(|q| q.distance(p))
            .fold(f32::INFINITY, f32::min)
    }

    #[test]
    fn the_distance_matches_a_full_search() {
        for closed in [false, true] {
            let bezier = sample(closed);
            let path = Path::new(&bezier);
            for i in 0..400 {
                let p = Vec2::new((i % 20) as f32 * 6.0, (i / 20) as f32 * 6.0 - 5.0);
                let expected = slow_distance(&bezier, p);
                let place = path.nearest(p, f32::INFINITY).unwrap();
                assert!((place.distance - expected).abs() < 0.06, "{p} {place:?}");
                let near = path.nearest(p, 15.0);
                if (expected - 15.0).abs() > 0.06 {
                    assert_eq!(near.is_some(), expected < 15.0, "{p}");
                }
                // La recherche par zone trouve la même distance.
                for limit in [15.0, 1000.0] {
                    let mut candidates = Vec::new();
                    path.candidates(p + Vec2::new(1.0, -1.5), 2.0, limit, &mut candidates);
                    let d = path.distance_among(&candidates, p);
                    if expected < limit {
                        assert!((d - expected).abs() < 0.01, "{p} {d}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_curve_without_handles_is_straight() {
        let bezier = Bezier {
            nodes: [[10.0, 10.0], [50.0, 10.0], [50.0, 10.0], [50.0, 40.0]]
                .map(|p| Node::corner(p.into()))
                .to_vec(),
            closed: false,
        };
        let path = Path::new(&bezier);
        let distance = |x, y| {
            let place = path.nearest(Vec2::new(x, y), f32::INFINITY);
            place.unwrap().distance
        };
        for (x, y, d) in [(30.0, 15.0, 5.0), (57.0, 30.0, 7.0), (0.0, 10.0, 10.0)] {
            assert!((distance(x, y) - d).abs() < 1e-3, "{x} {y}");
        }
    }

    #[test]
    fn a_swept_curve_keeps_its_shape() {
        // L'axe est en biais, et la courbe reste entre ses deux bouts.
        let bezier = Bezier {
            nodes: vec![
                node([20.0, 20.0], [0.0, 0.0], [20.0, 0.0]),
                node([50.0, 60.0], [-15.0, -8.0], [15.0, 8.0]),
                node([100.0, 60.0], [-20.0, 25.0], [0.0, 0.0]),
            ],
            closed: false,
        };
        let sweep = Sweep::new(&bezier).unwrap();
        let across = bezier.axis().unwrap().perp();
        for cubic in bezier.cubics() {
            for p in (0..=500).map(|i| position(cubic, i as f32 / 500.0)) {
                for shift in [-70.0, -3.0, 0.0, 12.5, 80.0] {
                    let q = p + across * shift;
                    let d = sweep.distance(q);
                    assert!((d - shift.abs()).abs() < 2e-3, "{p} {shift} {d}");
                    assert!(d <= sweep.farthest(q, q));
                }
            }
        }
        for p in sweep.outline(7.0).concat() {
            assert!((sweep.distance(p) - 7.0).abs() < 2e-3);
        }
    }

    #[test]
    fn a_swept_curve_is_continuous_beyond_its_ends() {
        let sweep = Sweep::new(&Bezier {
            nodes: vec![
                node([40.0, 50.0], [0.0; 2], [10.0, 5.0]),
                node([80.0, 50.0], [-10.0, 5.0], [0.0; 2]),
            ],
            closed: false,
        })
        .unwrap();
        // La courbe continue tout droit, sans angle.
        for (x, y) in [(20.0, 40.0), (100.0, 40.0), (40.0, 50.0), (80.0, 50.0)] {
            assert!(sweep.distance(Vec2::new(x, y)) < 1e-3, "{x} {y}");
        }
        let row: Vec<f32> = (0..=1200)
            .map(|i| sweep.distance(Vec2::new(i as f32 * 0.1, 90.0)))
            .collect();
        for w in row.windows(3) {
            assert!((w[0] - 2.0 * w[1] + w[2]).abs() < 2e-3, "{w:?}");
        }
    }

    #[test]
    fn a_curve_that_turns_back_is_swept_everywhere() {
        // Un S couché, une boucle, et un bout vertical.
        for nodes in [
            vec![
                node([20.0, 20.0], [0.0; 2], [100.0, 0.0]),
                node([60.0, 60.0], [-100.0, 0.0], [0.0; 2]),
            ],
            vec![
                node([20.0, 20.0], [0.0; 2], [-30.0, 40.0]),
                node([60.0, 20.0], [30.0, 40.0], [0.0; 2]),
            ],
            vec![
                node([20.0, 20.0], [0.0; 2], [0.0, 30.0]),
                node([60.0, 20.0], [0.0, 30.0], [0.0; 2]),
                node([90.0, 20.0], [0.0; 2], [0.0; 2]),
            ],
        ] {
            let closed = false;
            let sweep = Sweep::new(&Bezier { nodes, closed }).unwrap();
            for i in 0..40_000 {
                let p = Vec2::new((i % 200) as f32, (i / 200) as f32) * 0.6 - 10.0;
                let d = sweep.distance(p);
                assert!(d.is_finite() && d <= sweep.farthest(p, p) + 1e-3, "{p} {d}");
            }
        }
        let corner = Node::corner(Vec2::ONE);
        let nodes = vec![corner; 2];
        assert!(
            Sweep::new(&Bezier {
                nodes,
                closed: false
            })
            .is_none()
        );
    }

    #[test]
    fn a_new_node_keeps_the_shape() {
        for closed in [false, true] {
            let before = sample(closed);
            let path = Path::new(&before);
            for i in 0..if closed { 4 } else { 3 } {
                let mut after = before.clone();
                let place = Place {
                    cubic: i,
                    t: 0.3,
                    distance: 0.0,
                };
                let at = position(before.cubics()[i], 0.3);
                assert_eq!(after.insert(place), i + 1);
                assert!(after.nodes[i + 1].at().distance(at) < 1e-3);
                assert_eq!(after.nodes.len(), 5);
                for p in after.cubics().into_iter().flat_map(flatten) {
                    let place = path.nearest(p, f32::INFINITY).unwrap();
                    assert!(place.distance < 1e-2, "{i} {p}");
                }
            }
        }
    }

    #[test]
    fn a_smooth_node_stays_smooth_unless_it_is_freed() {
        let mut n = node([0.0; 2], [-10.0, 0.0], [20.0, 0.0]);
        n.set_handle(Side::After, Vec2::new(0.0, 5.0), false);
        assert!(n.handle(Side::Before).distance(Vec2::new(0.0, -10.0)) < 1e-4);
        n.set_handle(Side::After, Vec2::new(5.0, 0.0), true);
        assert!(n.handle(Side::Before).distance(Vec2::new(0.0, -10.0)) < 1e-4);
        assert!(!n.is_smooth());
        n.set_handle(Side::Before, Vec2::new(-3.0, -3.0), false);
        assert_eq!(n.after, [5.0, 0.0]);
    }

    #[test]
    fn smoothing_rounds_every_node() {
        for closed in [false, true] {
            let mut bezier = Bezier {
                nodes: [[0.0, 0.0], [40.0, 0.0], [40.0, 40.0], [0.0, 40.0]]
                    .map(|p| Node::corner(p.into()))
                    .to_vec(),
                closed,
            };
            bezier.smooth_all();
            assert!(bezier.nodes.iter().all(Node::is_smooth), "{bezier:?}");
            assert!(bezier.is_valid());
        }
    }

    #[test]
    fn the_outline_runs_at_the_right_distance() {
        for closed in [false, true] {
            let bezier = sample(closed);
            let path = Path::new(&bezier);
            let lines = path.outline(12.0);
            let points: Vec<Vec2> = lines.concat();
            for &p in &points {
                assert!((slow_distance(&bezier, p) - 12.0).abs() < 0.12, "{p}");
            }
            // Le contour passe partout où la distance vaut 12 mm.
            for i in 0..200 {
                for j in 0..200 {
                    let p = Vec2::new(i as f32, j as f32) * 0.8 - 20.0;
                    let d = path.nearest(p, f32::INFINITY).unwrap().distance;
                    if (d - 12.0).abs() < 0.05 {
                        let near = lines
                            .iter()
                            .flat_map(|l| l.windows(2))
                            .map(|s| {
                                let u = (p - s[0]).dot(s[1] - s[0])
                                    / (s[1] - s[0]).length_squared().max(1e-9);
                                p.distance(s[0].lerp(s[1], u.clamp(0.0, 1.0)))
                            })
                            .fold(f32::INFINITY, f32::min);
                        assert!(near < 1.2, "{p} : {near}");
                    }
                }
            }
        }
    }
}
