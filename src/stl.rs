//! Export STL binaire d'un bloc fermé : le relief, quatre flancs, un dessous.

use crate::heightfield::Heightfield;
use glam::Vec3;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU32, Ordering};

/// Échantillons gardés sur un axe. Le dernier est toujours présent : la pièce
/// garde donc ses dimensions exactes.
fn kept(count: usize, step: usize) -> Vec<usize> {
    let mut v: Vec<usize> = (0..count - 1).step_by(step.max(1)).collect();
    v.push(count - 1);
    v
}

/// Nombre de triangles pour une maille de `step` échantillons.
pub fn triangle_count(field: &Heightfield, step: usize) -> u64 {
    let cells = |n: usize| (n - 1).div_ceil(step.max(1)) as u64;
    let (w, d) = (cells(field.cols()), cells(field.rows()));
    // Dessus : 2 par maille. Flancs : 2 par segment. Dessous : 1 par segment.
    2 * w * d + 6 * (w + d)
}

/// Taille du fichier, en octets.
pub fn file_size(triangles: u64) -> u64 {
    84 + 50 * triangles
}

/// Écrit la pièce. L'origine est le coin de la base, Z vers le haut.
/// `progress` avance de 0 à 1000.
pub fn write(
    field: &Heightfield,
    base_mm: f32,
    step: usize,
    out: &mut impl Write,
    progress: &AtomicU32,
) -> io::Result<()> {
    let xs = kept(field.cols(), step);
    let ys = kept(field.rows(), step);
    let count = u32::try_from(triangle_count(field, step))
        .map_err(|_| io::Error::other("trop de triangles pour un fichier STL"))?;

    let mut header = [0u8; 80];
    let title = b"Terrain for Maker - unites : mm";
    header[..title.len()].copy_from_slice(title);
    out.write_all(&header)?;
    out.write_all(&count.to_le_bytes())?;

    // Le point le plus bas parmi ceux exportés, pour que l'épaisseur
    // demandée soit exacte.
    let lowest = ys
        .iter()
        .flat_map(|&y| xs.iter().map(move |&x| field.get(x, y)))
        .fold(f32::INFINITY, f32::min);
    let s = field.spacing();
    let top = |i: usize, j: usize| {
        let (x, y) = (xs[i], ys[j]);
        Vec3::new(
            x as f32 * s,
            y as f32 * s,
            field.get(x, y) - lowest + base_mm,
        )
    };
    let bottom = |i: usize, j: usize| Vec3::new(xs[i] as f32 * s, ys[j] as f32 * s, 0.0);
    let (w, d) = (xs.len() - 1, ys.len() - 1);

    let mut buffer = Vec::with_capacity(w * 100);
    for j in 0..d {
        buffer.clear();
        for i in 0..w {
            let (a, b) = (top(i, j), top(i + 1, j));
            let (c, e) = (top(i + 1, j + 1), top(i, j + 1));
            triangle(&mut buffer, a, b, c);
            triangle(&mut buffer, a, c, e);
        }
        out.write_all(&buffer)?;
        progress.store((j * 1000 / d) as u32, Ordering::Relaxed);
    }

    // Contour parcouru dans le sens direct, vu de dessus.
    let mut outline: Vec<(usize, usize)> = Vec::with_capacity(2 * (w + d));
    outline.extend((0..w).map(|i| (i, 0)));
    outline.extend((0..d).map(|j| (w, j)));
    outline.extend((1..=w).rev().map(|i| (i, d)));
    outline.extend((1..=d).rev().map(|j| (0, j)));
    let center = Vec3::new(field.width_mm() * 0.5, field.depth_mm() * 0.5, 0.0);
    buffer.clear();
    for (k, &(i, j)) in outline.iter().enumerate() {
        let (i2, j2) = outline[(k + 1) % outline.len()];
        let (a, b) = (bottom(i, j), bottom(i2, j2));
        triangle(&mut buffer, a, b, top(i2, j2));
        triangle(&mut buffer, a, top(i2, j2), top(i, j));
        triangle(&mut buffer, center, b, a);
    }
    out.write_all(&buffer)?;
    out.flush()?;
    progress.store(1000, Ordering::Relaxed);
    Ok(())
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

    fn export(field: &Heightfield, base: f32, step: usize) -> Vec<[Vec3; 3]> {
        let mut bytes = Vec::new();
        write(field, base, step, &mut bytes, &AtomicU32::new(0)).unwrap();
        let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as u64;
        assert_eq!(count, triangle_count(field, step));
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
    fn the_solid_is_closed_at_every_step() {
        let f = hills(38, 27);
        for step in [1, 2, 5, 100] {
            assert_watertight(&export(&f, 3.0, step));
        }
    }

    #[test]
    fn faces_point_outwards_and_the_volume_is_right() {
        let f = Heightfield::flat(100.0, 200.0, 2.0);
        let volume: f32 = export(&f, 3.0, 1)
            .iter()
            .map(|t| t[0].dot(t[1].cross(t[2])) / 6.0)
            .sum();
        assert!((volume - 100.0 * 200.0 * 3.0).abs() < 60.0, "{volume}");
    }

    #[test]
    fn size_and_thickness_match_the_request() {
        let f = hills(41, 33);
        for step in [1, 3, 7] {
            let triangles = export(&f, 2.5, step);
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
}
