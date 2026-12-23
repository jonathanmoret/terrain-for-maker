//! Import d'une image PNG comme relief : plus un point est clair, plus il est
//! haut.

use crate::grid::Grid;
use glam::Vec2;
use std::io::{BufRead, Seek};

/// Mémoire maximale acceptée pour décoder une image.
const MAX_BYTES: usize = 1 << 30;

#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    #[error("accès au fichier impossible : {0}")]
    Io(#[from] std::io::Error),
    #[error("ce fichier n'est pas une image PNG lisible")]
    Invalid,
    #[error("cette image est trop grande")]
    TooLarge,
}

impl From<png::DecodingError> for ImageError {
    fn from(e: png::DecodingError) -> Self {
        match e {
            png::DecodingError::IoError(e) if e.kind() != std::io::ErrorKind::UnexpectedEof => {
                Self::Io(e)
            }
            png::DecodingError::LimitsExceeded => Self::TooLarge,
            _ => Self::Invalid,
        }
    }
}

/// Image en niveaux de gris, de 0 (noir) à 1 (blanc).
pub struct Picture {
    pub grid: Grid,
    /// Nuances par canal : 8 ou 16 bits.
    pub bits: u8,
}

impl Picture {
    pub fn read(source: impl BufRead + Seek) -> Result<Self, ImageError> {
        let mut decoder = png::Decoder::new_with_limits(source, png::Limits { bytes: MAX_BYTES });
        decoder.set_transformations(png::Transformations::EXPAND);
        let mut reader = decoder.read_info()?;
        let size = reader.output_buffer_size().ok_or(ImageError::TooLarge)?;
        if size > MAX_BYTES {
            return Err(ImageError::TooLarge);
        }
        let mut bytes = vec![0; size];
        let info = reader.next_frame(&mut bytes)?;
        let (width, height) = (info.width as usize, info.height as usize);
        if width < 2 || height < 2 {
            return Err(ImageError::Invalid);
        }
        let channels = info.color_type.samples();
        let deep = info.bit_depth == png::BitDepth::Sixteen;
        let width_bytes = if deep { 2 } else { 1 };
        let mut data = Vec::with_capacity(width * height);
        for line in bytes.chunks(info.line_size).take(height) {
            for pixel in line.chunks(channels * width_bytes).take(width) {
                let value = |i: usize| {
                    if deep {
                        u16::from_be_bytes([pixel[2 * i], pixel[2 * i + 1]]) as f32 / 65535.0
                    } else {
                        pixel[i] as f32 / 255.0
                    }
                };
                data.push(if channels >= 3 {
                    0.2126 * value(0) + 0.7152 * value(1) + 0.0722 * value(2)
                } else {
                    value(0)
                });
            }
        }
        Ok(Self {
            grid: Grid::new(width, height, data),
            bits: if deep { 16 } else { 8 },
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Placement {
    /// Hauteur du noir.
    pub black_mm: f32,
    /// Hauteur du blanc.
    pub white_mm: f32,
    /// Déforme l'image pour la montrer entière. Sinon elle remplit le terrain
    /// en gardant ses proportions, et ce qui dépasse est coupé.
    pub stretch: bool,
    /// Adoucissement, en pixels. Il efface les marches d'une image 8 bits.
    pub smooth: f32,
}

impl Placement {
    /// Hauteurs d'un terrain de `cols` x `rows` points d'après l'image. Le haut de l'image se
    /// trouve au fond du terrain.
    pub fn heights(&self, picture: Picture, (cols, rows): (usize, usize)) -> Vec<f32> {
        let image = picture.grid.blurred(self.smooth);
        let terrain = Vec2::new((cols - 1) as f32, (rows - 1) as f32);
        let pixels = Vec2::new((image.width - 1) as f32, (image.height - 1) as f32);
        let mut scale = pixels / terrain;
        if !self.stretch {
            scale = Vec2::splat(scale.min_element());
        }
        let origin = (pixels - terrain * scale) * 0.5;
        let mut grid = image.mapped(cols, rows, scale, origin);
        // Dans l'image, y descend. Sur le terrain, il monte.
        for y in 0..grid.height / 2 {
            let (top, bottom) = grid.data.split_at_mut((grid.height - 1 - y) * grid.width);
            top[y * grid.width..(y + 1) * grid.width].swap_with_slice(&mut bottom[..grid.width]);
        }
        let range = self.white_mm - self.black_mm;
        for h in &mut grid.data {
            // La courbe d'agrandissement peut dépasser un peu.
            *h = self.black_mm + h.clamp(0.0, 1.0) * range;
        }
        grid.data
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn png(
        width: u32,
        height: u32,
        color: png::ColorType,
        bits: png::BitDepth,
        data: &[u8],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(bits);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(data).unwrap();
        writer.finish().unwrap();
        out
    }

    fn ramp16(width: u32, height: u32) -> Vec<u8> {
        // Noir à gauche, blanc à droite.
        let data: Vec<u8> = (0..width * height)
            .flat_map(|i| ((i % width * 65535 / (width - 1)) as u16).to_be_bytes())
            .collect();
        png(
            width,
            height,
            png::ColorType::Grayscale,
            png::BitDepth::Sixteen,
            &data,
        )
    }

    const FULL: Placement = Placement {
        black_mm: -5.0,
        white_mm: 35.0,
        stretch: true,
        smooth: 0.0,
    };

    #[test]
    fn black_and_white_reach_the_requested_heights() {
        let picture = Picture::read(Cursor::new(ramp16(50, 20))).unwrap();
        assert_eq!(picture.bits, 16);
        let size = (201, 101);
        let h = FULL.heights(picture, size);
        assert!((h[0] + 5.0).abs() < 1e-3 && (h[200] - 35.0).abs() < 1e-3);
        assert!((h[50 * 201 + 100] - 15.0).abs() < 0.05);
    }

    #[test]
    fn filling_keeps_the_proportions_and_crops() {
        // Une image large sur un terrain carré : les côtés sont coupés.
        let picture = Picture::read(Cursor::new(ramp16(401, 201))).unwrap();
        let size = (201, 201);
        let place = Placement {
            stretch: false,
            ..FULL
        };
        let h = place.heights(picture, size);
        assert!((h[0] - 5.0).abs() < 0.05, "{}", h[0]);
        assert!((h[200] - 25.0).abs() < 0.05, "{}", h[200]);
    }

    #[test]
    fn the_top_of_the_image_is_at_the_back_of_the_terrain() {
        let data = [255, 255, 0, 0, 0, 0];
        let bytes = png(2, 3, png::ColorType::Grayscale, png::BitDepth::Eight, &data);
        let size = (101, 101);
        let h = FULL.heights(Picture::read(Cursor::new(bytes)).unwrap(), size);
        assert!((h[0] + 5.0).abs() < 1e-3);
        assert!((h[100 * 101] - 35.0).abs() < 1e-3);
    }

    #[test]
    fn colour_and_transparent_images_are_read() {
        let data = [255, 255, 255, 0, 0, 0, 0, 255, 0, 0, 0, 9, 255, 255, 255, 9];
        let p = Picture::read(Cursor::new(png(
            2,
            2,
            png::ColorType::Rgba,
            png::BitDepth::Eight,
            &data,
        )))
        .unwrap();
        assert_eq!(p.bits, 8);
        for (v, e) in p.grid.data.iter().zip([1.0, 0.0, 0.0, 1.0]) {
            assert!((v - e).abs() < 1e-4);
        }
    }

    #[test]
    fn damaged_images_are_refused() {
        let bytes = ramp16(50, 20);
        for bad in [&bytes[..bytes.len() / 2], b"bonjour", b""] {
            assert!(Picture::read(Cursor::new(bad.to_vec())).is_err());
        }
    }
}
