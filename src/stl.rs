//! Export STL binaire d'un bloc fermé : le relief, quatre flancs, un dessous.
//!
//! Le dessus est découpé en carrés, eux-mêmes coupés en triangles rectangles
//! de plus en plus petits, là où le relief le demande. Une zone plate garde
//! donc très peu de triangles.

use crate::grid::Grid;
use crate::heightfield::Heightfield;
use crate::surface::sample;
use glam::{Vec2, Vec3};
use rayon::prelude::*;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU32, Ordering};

/// Mailles sur le côté d'un carré de départ. Une puissance de deux, car les
/// triangles se coupent toujours en deux.
const BLOCK: usize = 32;

/// Taille du fichier, en octets.
pub fn file_size(triangles: u64) -> u64 {
    84 + 50 * triangles
}

/// Point du maillage, en mailles.
type Node = (usize, usize);

/// La pièce à imprimer.
pub struct Solid {
    grid: Grid,
    /// Largeur et profondeur, en mm.
    size: Vec2,
    base_mm: f32,
    lowest: f32,
    /// Pour chaque point, écart maximal au relief si on ne coupe pas le
    /// triangle à cet endroit.
    errors: Vec<f32>,
}

impl Solid {
    /// Prépare une pièce dont la maille ne dépasse pas `cell_mm`.
    pub fn new(field: &Heightfield, cell_mm: f32, base_mm: f32) -> Self {
        let size = Vec2::new(field.width_mm(), field.depth_mm());
        // La petite marge évite un rang de carrés dû aux seuls arrondis.
        let cells = |side: f32| (side / cell_mm / BLOCK as f32 - 1e-3).ceil().max(1.0) as usize;
        let (w, h) = (cells(size.x) * BLOCK + 1, cells(size.y) * BLOCK + 1);
        let source = Grid::new(field.cols(), field.rows(), field.data().to_vec());
        let grid = if w >= source.width || h >= source.height {
            let scale = Vec2::new((source.width - 1) as f32, (source.height - 1) as f32)
                / Vec2::new((w - 1) as f32, (h - 1) as f32);
            let mut data = vec![0.0; w * h];
            data.par_chunks_mut(w).enumerate().for_each(|(y, line)| {
                for (x, v) in line.iter_mut().enumerate() {
                    *v = sample(&source, Vec2::new(x as f32, y as f32) * scale);
                }
            });
            Grid::new(w, h, data)
        } else {
            source.resampled(w, h)
        };
        let errors = errors(&grid);
        Self {
            size,
            base_mm,
            lowest: grid.min_max().0,
            grid,
            errors,
        }
    }

    /// Nombre de triangles pour rester à moins de `tolerance_mm` du relief.
    pub fn triangle_count(&self, tolerance_mm: f32) -> u64 {
        let top: u64 = self
            .blocks()
            .into_par_iter()
            .map(|block| {
                let mut count = 0;
                self.split_block(block, tolerance_mm, &mut |_| count += 1);
                count
            })
            .sum();
        top + 3 * self.outline(tolerance_mm).len() as u64
    }

    /// Écrit la pièce. L'origine est le coin de la base, Z vers le haut.
    /// `progress` avance de 0 à 1000.
    pub fn write(
        &self,
        tolerance_mm: f32,
        out: &mut impl Write,
        progress: &AtomicU32,
    ) -> io::Result<()> {
        let count = u32::try_from(self.triangle_count(tolerance_mm))
            .map_err(|_| io::Error::other("trop de triangles pour un fichier STL"))?;
        let mut header = [0u8; 80];
        let title = b"Terrain for Maker - unites : mm";
        header[..title.len()].copy_from_slice(title);
        out.write_all(&header)?;
        out.write_all(&count.to_le_bytes())?;

        let blocks = self.blocks();
        for (k, group) in blocks.chunks(256).enumerate() {
            let parts: Vec<Vec<u8>> = group
                .par_iter()
                .map(|&block| {
                    let mut bytes = Vec::new();
                    self.split_block(block, tolerance_mm, &mut |t: [Node; 3]| {
                        let [a, b, c] = t.map(|n| self.top(n));
                        triangle(&mut bytes, a, b, c);
                    });
                    bytes
                })
                .collect();
            for part in parts {
                out.write_all(&part)?;
            }
            let done = k * 256 + group.len();
            progress.store((done * 1000 / blocks.len()) as u32, Ordering::Relaxed);
        }

        let outline = self.outline(tolerance_mm);
        let bottom = |n: Node| self.top(n).with_z(0.0);
        let center = (self.size * 0.5).extend(0.0);
        let mut bytes = Vec::with_capacity(outline.len() * 150);
        for (k, &n) in outline.iter().enumerate() {
            let next = outline[(k + 1) % outline.len()];
            triangle(&mut bytes, bottom(n), bottom(next), self.top(next));
            triangle(&mut bytes, bottom(n), self.top(next), self.top(n));
            triangle(&mut bytes, center, bottom(next), bottom(n));
        }
        out.write_all(&bytes)?;
        out.flush()?;
        progress.store(1000, Ordering::Relaxed);
        Ok(())
    }

    /// Largeur, profondeur et hauteur de la pièce, en mm.
    pub fn dimensions(&self) -> Vec3 {
        let height = self.grid.min_max().1 - self.lowest + self.base_mm;
        self.size.extend(height)
    }

    fn top(&self, (x, y): Node) -> Vec3 {
        let (w, h) = (self.grid.width, self.grid.height);
        Vec3::new(
            x as f32 / (w - 1) as f32 * self.size.x,
            y as f32 / (h - 1) as f32 * self.size.y,
            self.grid.data[y * w + x] - self.lowest + self.base_mm,
        )
    }

    fn blocks(&self) -> Vec<Node> {
        let (w, h) = (self.grid.width / BLOCK, self.grid.height / BLOCK);
        (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).collect()
    }

    /// Donne tous les triangles d'un carré, dans le sens direct.
    fn split_block(&self, block: Node, tolerance: f32, each: &mut impl FnMut([Node; 3])) {
        for half in halves(block) {
            self.split(half, tolerance, each);
        }
    }

    /// Milieu du grand côté, s'il faut y couper le triangle. Les deux premiers
    /// sommets bordent ce côté.
    fn cut(&self, [a, b, _]: [Node; 3], tolerance: f32) -> Option<Node> {
        let (x, y) = (a.0 + b.0, a.1 + b.1);
        let m = (x / 2, y / 2);
        let exists = x.is_multiple_of(2) && y.is_multiple_of(2);
        (exists && self.errors[m.1 * self.grid.width + m.0] > tolerance).then_some(m)
    }

    fn split(&self, t: [Node; 3], tolerance: f32, each: &mut impl FnMut([Node; 3])) {
        let Some(m) = self.cut(t, tolerance) else {
            return each(t);
        };
        let [a, b, c] = t;
        self.split([c, a, m], tolerance, each);
        self.split([b, c, m], tolerance, each);
    }

    /// Triangle qui contient une position, donnée en mailles.
    fn triangle_at(&self, p: Vec2, tolerance: f32) -> [Node; 3] {
        let last = Vec2::new((self.grid.width - 1) as f32, (self.grid.height - 1) as f32);
        let block = (p.clamp(Vec2::ZERO, last - 0.01) / BLOCK as f32).as_usizevec2();
        let at = |n: Node| Vec2::new(n.0 as f32, n.1 as f32);
        let [half, other] = halves(block.into());
        let [a, b, c] = half.map(at);
        let mut t = if (b - a).perp_dot(p - a) * (b - a).perp_dot(c - a) >= 0.0 {
            half
        } else {
            other
        };
        while let Some(m) = self.cut(t, tolerance) {
            let [a, b, c] = t;
            // La coupe est perpendiculaire au grand côté.
            t = if (p - at(m)).dot(at(a) - at(b)) > 0.0 {
                [c, a, m]
            } else {
                [b, c, m]
            };
        }
        t
    }

    /// Image de la pièce vue de dessus, éclairée de côté, `side` pixels au
    /// plus. Donne la largeur, la hauteur et les pixels gris.
    pub fn shaded(&self, tolerance_mm: f32, side: usize) -> (usize, usize, Vec<u8>) {
        let pixels = self.size / self.size.max_element() * side as f32;
        let (w, h) = (pixels.x.ceil() as usize, pixels.y.ceil() as usize);
        let nodes = Vec2::new((self.grid.width - 1) as f32, (self.grid.height - 1) as f32);
        let scale = nodes / Vec2::new(w as f32, h as f32);
        let light = Vec3::new(-0.5, 0.5, 0.7).normalize();
        let shades = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let p = Vec2::new((i % w) as f32 + 0.5, (h - 1 - i / w) as f32 + 0.5) * scale;
                let [a, b, c] = self.triangle_at(p, tolerance_mm).map(|n| self.top(n));
                let normal = (b - a).cross(c - a).normalize_or_zero();
                (40.0 + 215.0 * normal.dot(light).max(0.0)) as u8
            })
            .collect();
        (w, h, shades)
    }

    /// Points gardés sur le contour, dans le sens direct vu de dessus.
    fn outline(&self, tolerance: f32) -> Vec<Node> {
        let (w, h) = (self.grid.width - 1, self.grid.height - 1);
        let bottom = (0..w).map(|x| (x, 0));
        let right = (0..h).map(|y| (w, y));
        let top = (1..=w).rev().map(|x| (x, h));
        let left = (1..=h).rev().map(|y| (0, y));
        bottom
            .chain(right)
            .chain(top)
            .chain(left)
            .filter(|&(x, y)| {
                let corner = x.is_multiple_of(BLOCK) && y.is_multiple_of(BLOCK);
                corner || self.errors[y * self.grid.width + x] > tolerance
            })
            .collect()
    }
}

/// Les deux grands triangles d'un carré, dans le sens direct. Les diagonales
/// alternent, comme à toutes les échelles.
fn halves((i, j): Node) -> [[Node; 3]; 2] {
    let corner = |x: usize, y: usize| ((i + x) * BLOCK, (j + y) * BLOCK);
    let (a, b, c, d) = (corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1));
    if (i + j).is_multiple_of(2) {
        [[c, a, b], [a, c, d]]
    } else {
        [[b, d, a], [d, b, c]]
    }
}

/// Calcule l'écart à chaque point, des plus petits triangles aux plus grands.
/// L'écart d'un point s'ajoute à celui des triangles qu'il contient : la
/// limite demandée est donc toujours tenue, et deux triangles voisins se
/// coupent toujours au même endroit.
fn errors(grid: &Grid) -> Vec<f32> {
    let (w, h) = (grid.width, grid.height);
    let mut errors = vec![0.0f32; w * h];
    let height = |x: usize, y: usize| grid.data[y * w + x];
    // Le plus grand écart parmi les points voisins qui existent.
    let around = |errors: &[f32], x: usize, y: usize, offsets: [(isize, isize); 4]| {
        offsets
            .iter()
            .filter_map(|&(dx, dy)| {
                let (x, y) = (x.checked_add_signed(dx)?, y.checked_add_signed(dy)?);
                (x < w && y < h).then(|| errors[y * w + x])
            })
            .fold(0.0, f32::max)
    };
    let mut side = 2;
    while side <= BLOCK {
        let half = side / 2;
        // Milieux des côtés des carrés.
        let near = (side / 4) as isize;
        let lines: Vec<Vec<f32>> = (0..h)
            .into_par_iter()
            .step_by(half)
            .map(|y| {
                let flat = y.is_multiple_of(side);
                (if flat { half } else { 0 }..w)
                    .step_by(side)
                    .map(|x| {
                        let ends = if flat {
                            height(x - half, y) + height(x + half, y)
                        } else {
                            height(x, y - half) + height(x, y + half)
                        };
                        let inner = if near > 0 {
                            let n = near;
                            around(&errors, x, y, [(-n, -n), (n, -n), (-n, n), (n, n)])
                        } else {
                            0.0
                        };
                        (height(x, y) - ends * 0.5).abs() + inner
                    })
                    .collect()
            })
            .collect();
        for (k, line) in lines.iter().enumerate() {
            let y = k * half;
            let first = if y.is_multiple_of(side) { half } else { 0 };
            for (i, e) in line.iter().enumerate() {
                errors[y * w + first + i * side] = *e;
            }
        }
        // Centres des carrés, au milieu d'une diagonale.
        let n = half as isize;
        let lines: Vec<Vec<f32>> = (half..h)
            .into_par_iter()
            .step_by(side)
            .map(|y| {
                (half..w)
                    .step_by(side)
                    .map(|x| {
                        let even = (x / side + y / side).is_multiple_of(2);
                        let ends = if even {
                            height(x - half, y - half) + height(x + half, y + half)
                        } else {
                            height(x + half, y - half) + height(x - half, y + half)
                        };
                        let inner = around(&errors, x, y, [(-n, 0), (n, 0), (0, -n), (0, n)]);
                        (height(x, y) - ends * 0.5).abs() + inner
                    })
                    .collect()
            })
            .collect();
        for (k, line) in lines.iter().enumerate() {
            for (i, e) in line.iter().enumerate() {
                errors[(half + k * side) * w + half + i * side] = *e;
            }
        }
        side *= 2;
    }
    errors
}

fn triangle(out: &mut Vec<u8>, a: Vec3, b: Vec3, c: Vec3) {
    let normal = (b - a).cross(c - a).normalize_or_zero();
    for v in [normal, a, b, c] {
        for f in v.to_array() {
            out.extend_from_slice(&f.to_le_bytes());
        }
    }
    out.extend_from_slice(&[0, 0]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn export(field: &Heightfield, base: f32, cell: f32, tolerance: f32) -> Vec<[Vec3; 3]> {
        let mut bytes = Vec::new();
        let solid = Solid::new(field, cell, base);
        solid
            .write(tolerance, &mut bytes, &AtomicU32::new(0))
            .unwrap();
        let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as u64;
        assert_eq!(count, solid.triangle_count(tolerance));
        assert_eq!(bytes.len() as u64, file_size(count));
        bytes[84..]
            .chunks(50)
            .map(|t| {
                let f = |k: usize| f32::from_le_bytes(t[k * 4..k * 4 + 4].try_into().unwrap());
                let v = |k: usize| Vec3::new(f(k), f(k + 1), f(k + 2));
                [v(3), v(6), v(9)]
            })
            .collect()
    }

    fn hills(cols: usize, rows: usize) -> Heightfield {
        let data = (0..cols * rows)
            .map(|i| ((i % cols) as f32 * 0.3).sin() * 4.0 + ((i / cols) as f32 * 0.2).cos() * 3.0)
            .collect();
        Heightfield::from_data(cols, rows, 0.5, data)
    }

    /// Chaque arête doit servir une fois dans chaque sens : la pièce est
    /// alors fermée et toutes ses faces sont orientées pareil.
    fn assert_watertight(triangles: &[[Vec3; 3]]) {
        let key = |v: Vec3| v.to_array().map(f32::to_bits);
        let mut edges: HashMap<_, i32> = HashMap::new();
        for t in triangles {
            assert!(
                (t[1] - t[0]).cross(t[2] - t[0]).length() > 0.0,
                "triangle plat"
            );
            for k in 0..3 {
                *edges.entry((key(t[k]), key(t[(k + 1) % 3]))).or_default() += 1;
            }
        }
        for (&(a, b), &n) in &edges {
            assert_eq!(n, 1);
            assert_eq!(edges.get(&(b, a)), Some(&1));
        }
    }

    #[test]
    fn the_solid_is_closed_at_every_fineness() {
        let f = hills(90, 141);
        for cell in [0.2, 0.5, 1.7] {
            for tolerance in [0.0, 0.05, 0.4, 100.0] {
                assert_watertight(&export(&f, 3.0, cell, tolerance));
            }
        }
    }

    #[test]
    fn faces_point_outwards_and_the_volume_is_right() {
        let f = Heightfield::flat(100.0, 200.0, 2.0);
        let volume: f32 = export(&f, 3.0, 1.0, 0.01)
            .iter()
            .map(|t| t[0].dot(t[1].cross(t[2])) / 6.0)
            .sum();
        assert!((volume - 100.0 * 200.0 * 3.0).abs() < 60.0, "{volume}");
    }

    #[test]
    fn size_and_thickness_match_the_request() {
        let f = hills(41, 33);
        for cell in [0.3, 0.5, 2.0] {
            let triangles = export(&f, 2.5, cell, 0.0);
            let all = || triangles.iter().flatten();
            let max = all().fold(Vec3::MIN, |m, &v| m.max(v));
            let min = all().fold(Vec3::MAX, |m, &v| m.min(v));
            assert_eq!(min, Vec3::ZERO);
            assert_eq!((max.x, max.y), (20.0, 16.0));
            let lowest_top = all()
                .map(|v| v.z)
                .filter(|&z| z > 0.0)
                .fold(f32::MAX, f32::min);
            assert!((lowest_top - 2.5).abs() < 1e-5);
        }
    }

    #[test]
    fn flat_areas_are_light_and_the_relief_stays_within_the_tolerance() {
        // Un plateau avec une seule colline.
        let hill = |p: Vec2| 12.0 * (1.0 - p.distance(Vec2::new(30.0, 40.0)) / 15.0).max(0.0);
        let data = (0..401 * 401)
            .map(|i| hill(Vec2::new((i % 401) as f32, (i / 401) as f32) * 0.25))
            .collect();
        let f = Heightfield::from_data(401, 401, 0.25, data);
        let solid = Solid::new(&f, 0.25, 2.0);
        let tolerance = 0.05;
        assert!(solid.triangle_count(tolerance) * 10 < solid.triangle_count(-1.0));

        let (w, mut checked) = (solid.grid.width, 0);
        for block in solid.blocks() {
            solid.split_block(block, tolerance, &mut |t: [Node; 3]| {
                let [a, b, c] = t.map(|n| solid.top(n));
                let xs = t.map(|n| n.0);
                let ys = t.map(|n| n.1);
                let cross = |u: Vec3, v: Vec3| u.truncate().perp_dot(v.truncate());
                let area = cross(b - a, c - a);
                assert!(area > 0.0);
                for y in *ys.iter().min().unwrap()..=*ys.iter().max().unwrap() {
                    for x in *xs.iter().min().unwrap()..=*xs.iter().max().unwrap() {
                        let p = solid.top((x, y));
                        let (u, v) = (cross(p - a, c - a) / area, cross(b - a, p - a) / area);
                        if u < -1e-4 || v < -1e-4 || u + v > 1.0001 {
                            continue;
                        }
                        let z = a.z + (b.z - a.z) * u + (c.z - a.z) * v;
                        assert!((z - p.z).abs() <= tolerance + 1e-3);
                        checked += 1;
                    }
                }
            });
        }
        assert!(checked >= w * w);

        // Le triangle trouvé sous un point le contient bien.
        for i in 0..5000 {
            let p = Vec2::new((i * 37 % 997) as f32, (i * 61 % 991) as f32) / 997.0;
            let p = p * (w - 1) as f32;
            let t = solid.triangle_at(p, tolerance);
            let [a, b, c] = t.map(|n| Vec2::new(n.0 as f32, n.1 as f32));
            for (a, b) in [(a, b), (b, c), (c, a)] {
                assert!((b - a).perp_dot(p - a) >= -1e-2);
            }
        }
    }
}
