//! Export du relief en image PNG : plus un point est haut, plus il est clair.

use crate::grid::Grid;
use crate::heightfield::Heightfield;
use std::io::{self, Write};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// Pixels sur le grand côté.
    pub side: usize,
    /// 65 536 nuances au lieu de 256.
    pub deep: bool,
    /// Le haut devient noir et le bas blanc.
    pub inverted: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            side: 2048,
            deep: true,
            inverted: false,
        }
    }
}

/// Image prête à écrire. La première ligne est l'arrière du terrain, comme
/// en vue de dessus.
pub struct Heightmap {
    pub width: usize,
    pub height: usize,
    /// Nuance de chaque pixel, de 0 à 1.
    pub shades: Vec<f32>,
    /// Hauteurs extrêmes, en mm.
    pub range: (f32, f32),
    deep: bool,
    pixels_per_metre: u32,
}

/// Largeur et hauteur de l'image en pixels.
pub fn pixels(field: &Heightfield, side: usize) -> (usize, usize) {
    let (cols, rows) = (field.cols(), field.rows());
    if side == cols.max(rows) {
        return (cols, rows);
    }
    let ratio = side as f32 / field.width_mm().max(field.depth_mm());
    let size = |mm: f32| ((mm * ratio).round() as usize).max(2);
    (size(field.width_mm()), size(field.depth_mm()))
}

impl Heightmap {
    pub fn new(field: &Heightfield, settings: &Settings) -> Self {
        let (width, height) = pixels(field, settings.side);
        let source = Grid::new(field.cols(), field.rows(), field.data().to_vec());
        let grid = source.resampled(width, height);
        let (lo, hi) = grid.min_max();
        let scale = if hi - lo > 1e-4 { 1.0 / (hi - lo) } else { 0.0 };
        let shades = grid
            .data
            .rchunks(width)
            .flatten()
            .map(|h| {
                let v = ((h - lo) * scale).clamp(0.0, 1.0);
                if settings.inverted { 1.0 - v } else { v }
            })
            .collect();
        Self {
            width,
            height,
            shades,
            range: (lo, hi),
            deep: settings.deep,
            pixels_per_metre: ((width - 1) as f32 * 1000.0 / field.width_mm()).round() as u32,
        }
    }

    pub fn write_png(&self, out: impl Write) -> io::Result<()> {
        let mut encoder = png::Encoder::new(out, self.width as u32, self.height as u32);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(if self.deep {
            png::BitDepth::Sixteen
        } else {
            png::BitDepth::Eight
        });
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: self.pixels_per_metre,
            yppu: self.pixels_per_metre,
            unit: png::Unit::Meter,
        }));
        let (lo, hi) = self.range;
        encoder.add_text_chunk("Comment".into(), format!("min {lo:.3} mm, max {hi:.3} mm"))?;
        let mut writer = encoder.write_header()?;
        let bytes: Vec<u8> = if self.deep {
            let wide = |v: &f32| ((v * 65535.0).round() as u16).to_be_bytes();
            self.shades.iter().flat_map(wide).collect()
        } else {
            let short = |v: &f32| (v * 255.0).round() as u8;
            self.shades.iter().map(short).collect()
        };
        writer.write_image_data(&bytes)?;
        writer.finish()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{Picture, Placement};
    use std::io::Cursor;

    /// Une pente vers la droite et vers l'arrière.
    fn slope() -> Heightfield {
        let data = (0..301 * 201)
            .map(|i| (i % 301) as f32 * 0.05 + (i / 301) as f32 * 0.02 - 3.0)
            .collect();
        Heightfield::from_data(301, 201, 0.5, data)
    }

    fn read(map: &Heightmap) -> Picture {
        let mut bytes = Vec::new();
        map.write_png(&mut bytes).unwrap();
        Picture::read(Cursor::new(bytes)).unwrap()
    }

    #[test]
    fn an_exported_image_gives_the_same_terrain_when_imported() {
        let f = slope();
        let settings = Settings {
            side: 301,
            ..Default::default()
        };
        let map = Heightmap::new(&f, &settings);
        assert_eq!((map.width, map.height), (301, 201));
        let picture = read(&map);
        assert_eq!(picture.bits, 16);
        let placement = Placement {
            black_mm: map.range.0,
            white_mm: map.range.1,
            smooth: 0.0,
            stretch: true,
        };
        for (a, b) in placement.heights(picture, (301, 201)).iter().zip(f.data()) {
            assert!((a - b).abs() < 1e-3, "{a} {b}");
        }
    }

    #[test]
    fn the_back_of_the_terrain_is_at_the_top_and_high_is_white() {
        let settings = Settings {
            side: 150,
            deep: false,
            inverted: false,
        };
        let map = Heightmap::new(&slope(), &settings);
        assert_eq!((map.width, map.height), (150, 100));
        let picture = read(&map);
        assert_eq!(picture.bits, 8);
        let d = &picture.grid.data;
        assert_eq!((d[149], d[99 * 150]), (1.0, 0.0));
        let inverted = Settings {
            inverted: true,
            ..settings
        };
        assert_eq!(
            read(&Heightmap::new(&slope(), &inverted)).grid.data[149],
            0.0
        );
    }

    #[test]
    fn a_flat_terrain_is_accepted() {
        let map = Heightmap::new(&Heightfield::flat(100.0, 100.0, 1.0), &Settings::default());
        assert!(read(&map).grid.data.iter().all(|&v| v == 0.0));
    }
}
