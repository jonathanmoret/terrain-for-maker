//! Les pinceaux. Ils travaillent sur le processeur, en parallèle, et
//! seulement dans la zone touchée.

use crate::heightfield::{Heightfield, Rect, accumulate};
use crate::history::History;
use crate::limits::Limits;
use glam::Vec2;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Raise,
    Lower,
    Smooth,
    Flatten,
}

/// Façon dont l'effet diminue du centre vers le bord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Falloff {
    Soft,
    Linear,
    Dome,
    Hard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tip {
    Round,
    Square,
}

#[derive(Clone, Copy, Debug)]
pub struct Brush {
    pub radius_mm: f32,
    /// Vitesse au centre pour élever et abaisser, en mm par seconde.
    pub speed: f32,
    /// Force pour lisser et aplanir, entre 0 et 1.
    pub force: f32,
    pub falloff: Falloff,
    pub tip: Tip,
    /// Hauteurs que le pinceau ne dépasse pas.
    pub limits: Option<Limits>,
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            radius_mm: 15.0,
            speed: 10.0,
            force: 0.5,
            falloff: Falloff::Soft,
            tip: Tip::Round,
            limits: None,
        }
    }
}

impl Brush {
    /// Poids de l'effet pour un décalage donné, entre 0 et 1.
    pub fn weight(&self, offset_mm: Vec2) -> f32 {
        let d = match self.tip {
            Tip::Round => offset_mm.length(),
            Tip::Square => offset_mm.abs().max_element(),
        } / self.radius_mm;
        if d >= 1.0 {
            return 0.0;
        }
        match self.falloff {
            Falloff::Soft => {
                let t = 1.0 - d;
                t * t * (3.0 - 2.0 * t)
            }
            Falloff::Linear => 1.0 - d,
            Falloff::Dome => (1.0 - d * d).sqrt(),
            // Une fine transition évite un bord en escalier.
            Falloff::Hard => ((1.0 - d) / 0.08).min(1.0),
        }
    }

    fn hold(&self, before: f32, after: f32) -> f32 {
        self.limits.map_or(after, |l| l.hold(before, after))
    }

    fn rect(&self, field: &Heightfield, center: Vec2) -> Option<Rect> {
        let s = field.spacing();
        let lo = ((center - self.radius_mm) / s).floor().max(Vec2::ZERO);
        let hi = ((center + self.radius_mm) / s).ceil() + 1.0;
        let rect = Rect {
            x0: lo.x as usize,
            y0: lo.y as usize,
            x1: (hi.x.max(0.0) as usize).min(field.cols()),
            y1: (hi.y.max(0.0) as usize).min(field.rows()),
        };
        (rect.x0 < rect.x1 && rect.y0 < rect.y1).then_some(rect)
    }
}

/// Un geste, du clic au relâchement du bouton.
pub struct Stroke {
    last: Vec2,
    flatten_height: f32,
}

impl Stroke {
    pub fn begin(field: &Heightfield, history: &mut History, at: Vec2) -> Self {
        history.begin();
        Self {
            last: at,
            flatten_height: field.sample(at.x, at.y),
        }
    }

    /// Avance le pinceau jusqu'à `to`. `dt` est le temps écoulé en secondes :
    /// l'effet total ne dépend donc pas du nombre d'images par seconde.
    pub fn advance(
        &mut self,
        field: &mut Heightfield,
        history: &mut History,
        brush: &Brush,
        tool: Tool,
        to: Vec2,
        dt: f32,
    ) -> Option<Rect> {
        let distance = self.last.distance(to);
        let dabs = (distance / (brush.radius_mm * 0.25))
            .ceil()
            .clamp(1.0, 64.0) as usize;
        let dt = dt / dabs as f32;
        let mut dirty = None;
        for i in 1..=dabs {
            let center = self.last.lerp(to, i as f32 / dabs as f32);
            let Some(rect) = brush.rect(field, center) else {
                continue;
            };
            history.record(field, rect);
            match tool {
                Tool::Raise => add(field, brush, center, rect, brush.speed * dt),
                Tool::Lower => add(field, brush, center, rect, -brush.speed * dt),
                Tool::Smooth => smooth(field, brush, center, rect, dt),
                Tool::Flatten => {
                    let target = self.flatten_height;
                    let rate = blend_rate(brush.force, dt);
                    edit(field, brush, center, rect, |h, w| {
                        h + (target - h) * (w * rate)
                    });
                }
            }
            accumulate(&mut dirty, Some(rect));
        }
        self.last = to;
        if let Some(rect) = dirty {
            field.refresh_bounds(rect);
        }
        dirty
    }
}

/// Part du chemin parcourue vers la cible pendant `dt`.
fn blend_rate(force: f32, dt: f32) -> f32 {
    1.0 - (-force * 12.0 * dt).exp()
}

fn edit(
    field: &mut Heightfield,
    brush: &Brush,
    center: Vec2,
    rect: Rect,
    f: impl Fn(f32, f32) -> f32 + Sync,
) {
    let (cols, s) = (field.cols(), field.spacing());
    field.data_mut()[rect.y0 * cols..rect.y1 * cols]
        .par_chunks_mut(cols)
        .with_min_len(16)
        .enumerate()
        .for_each(|(i, line)| {
            let dy = (rect.y0 + i) as f32 * s - center.y;
            for (h, x) in line[rect.x0..rect.x1].iter_mut().zip(rect.x0..) {
                let w = brush.weight(Vec2::new(x as f32 * s - center.x, dy));
                if w > 0.0 {
                    *h = brush.hold(*h, f(*h, w));
                }
            }
        });
}

fn add(field: &mut Heightfield, brush: &Brush, center: Vec2, rect: Rect, amount: f32) {
    edit(field, brush, center, rect, |h, w| h + w * amount);
}

/// Rapproche chaque point de la moyenne de ses voisins. Le voisinage grandit
/// avec le pinceau : l'effet reste visible même sur un terrain très fin.
fn smooth(field: &mut Heightfield, brush: &Brush, center: Vec2, rect: Rect, dt: f32) {
    let kernel = ((brush.radius_mm / field.spacing() * 0.12).round() as usize).max(1);
    let soft = Blurred::new(field, rect, kernel);
    // Position de chaque colonne dans la grille floue.
    let columns: Vec<(usize, f32)> = (rect.x0..rect.x1)
        .map(|x| soft.locate(x - soft.origin.0, soft.width))
        .collect();
    let rate = blend_rate(brush.force, dt);
    let (cols, s) = (field.cols(), field.spacing());
    field.data_mut()[rect.y0 * cols..rect.y1 * cols]
        .par_chunks_mut(cols)
        .with_min_len(16)
        .enumerate()
        .for_each_init(Vec::new, |row, (i, line)| {
            let y = rect.y0 + i;
            soft.row(y - soft.origin.1, row);
            let dy = y as f32 * s - center.y;
            for ((h, &(k, t)), x) in line[rect.x0..rect.x1]
                .iter_mut()
                .zip(&columns)
                .zip(rect.x0..)
            {
                let w = brush.weight(Vec2::new(x as f32 * s - center.x, dy));
                let b = row[k] + (row[k + 1] - row[k]) * t;
                *h = brush.hold(*h, *h + (b - *h) * (w * rate));
            }
        });
}

/// Copie floue d'une zone du terrain. Un flou large se calcule sur une grille
/// réduite : le résultat est presque le même, pour bien moins de travail.
struct Blurred {
    /// Premier échantillon du terrain couvert.
    origin: (usize, usize),
    /// Échantillons du terrain par point de la grille, sur chaque axe.
    factor: usize,
    width: usize,
    height: usize,
    data: Vec<f32>,
}

impl Blurred {
    fn new(field: &Heightfield, rect: Rect, kernel: usize) -> Self {
        let factor = (kernel / 4).max(1);
        // Une marge évite que le bord de la zone influence le résultat.
        let margin = kernel * 2 + factor;
        let ext = Rect {
            x0: rect.x0.saturating_sub(margin),
            y0: rect.y0.saturating_sub(margin),
            x1: (rect.x1 + margin).min(field.cols()),
            y1: (rect.y1 + margin).min(field.rows()),
        };
        let width = ext.width().div_ceil(factor);
        let height = ext.height().div_ceil(factor);
        let (cols, heights) = (field.cols(), field.data());
        let mut data = vec![0.0; width * height];
        data.par_chunks_mut(width)
            .with_min_len(16usize.div_ceil(factor))
            .enumerate()
            .for_each(|(j, line)| {
                let y0 = ext.y0 + j * factor;
                let rows = y0..(y0 + factor).min(ext.y1);
                for y in rows.clone() {
                    let source = &heights[y * cols + ext.x0..y * cols + ext.x1];
                    for (mean, block) in line.iter_mut().zip(source.chunks(factor)) {
                        *mean += block.iter().sum::<f32>() / (block.len() * rows.len()) as f32;
                    }
                }
            });

        let kernel = (kernel / factor).max(1);
        let mut turned = vec![0.0; width * height];
        blur_lines(&mut data, width, kernel);
        transpose(&data, &mut turned, width);
        blur_lines(&mut turned, height, kernel);
        transpose(&turned, &mut data, height);
        Self {
            origin: (ext.x0, ext.y0),
            factor,
            width,
            height,
            data,
        }
    }

    /// Point de la grille qui précède un échantillon, et avancée vers le
    /// suivant.
    fn locate(&self, sample: usize, count: usize) -> (usize, f32) {
        let f = self.factor as f32;
        let p = ((sample as f32 + 0.5) / f - 0.5).clamp(0.0, (count - 1) as f32);
        let k = (p as usize).min(count.saturating_sub(2));
        (k, p - k as f32)
    }

    /// Ligne de la grille interpolée à la hauteur d'un échantillon.
    fn row(&self, sample: usize, out: &mut Vec<f32>) {
        let (k, t) = self.locate(sample, self.height);
        let line = |j: usize| {
            let j = j.min(self.height - 1);
            &self.data[j * self.width..(j + 1) * self.width]
        };
        out.clear();
        out.extend(
            line(k)
                .iter()
                .zip(line(k + 1))
                .map(|(a, b)| a + (b - a) * t),
        );
        // La dernière colonne garde toujours un voisin.
        out.push(out[self.width - 1]);
    }
}

fn blur_lines(data: &mut [f32], width: usize, kernel: usize) {
    data.par_chunks_mut(width).with_min_len(16).for_each_init(
        || vec![0.0f32; width],
        |copy, line| {
            for _ in 0..2 {
                copy.copy_from_slice(line);
                // Somme glissante, en f64 pour ne pas accumuler d'erreur.
                let mut sum: f64 = copy[..kernel.min(width)].iter().map(|&v| v as f64).sum();
                let mut count = kernel.min(width);
                for x in 0..width {
                    if x + kernel < width {
                        sum += copy[x + kernel] as f64;
                        count += 1;
                    }
                    if x > kernel {
                        sum -= copy[x - kernel - 1] as f64;
                        count -= 1;
                    }
                    line[x] = (sum / count as f64) as f32;
                }
            }
        },
    );
}

fn transpose(src: &[f32], dst: &mut [f32], src_width: usize) {
    let src_height = src.len() / src_width;
    dst.par_chunks_mut(src_height)
        .with_min_len(16)
        .enumerate()
        .for_each(|(x, line)| {
            for (y, v) in line.iter_mut().enumerate() {
                *v = src[y * src_width + x];
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(field: &mut Heightfield, brush: &Brush, tool: Tool, path: &[Vec2], frames: usize) {
        let mut history = History::default();
        let mut stroke = Stroke::begin(field, &mut history, path[0]);
        for &p in path {
            for _ in 0..frames {
                stroke.advance(field, &mut history, brush, tool, p, 1.0 / frames as f32);
            }
        }
        history.commit();
    }

    #[test]
    fn raising_adds_speed_times_time_at_the_centre_only() {
        let brush = Brush {
            radius_mm: 10.0,
            speed: 5.0,
            ..Default::default()
        };
        let c = Vec2::splat(50.0);
        for frames in [1, 7, 60] {
            let mut f = Heightfield::flat(100.0, 100.0, 1.0);
            run(&mut f, &brush, Tool::Raise, &[c], frames);
            assert!((f.get(50, 50) - 5.0).abs() < 1e-3);
            assert_eq!(f.get(50, 61), 0.0);
            assert!(f.get(50, 55) > 0.0 && f.get(50, 55) < 5.0);
        }
    }

    #[test]
    fn lowering_mirrors_raising() {
        let brush = Brush::default();
        let mut f = Heightfield::flat(100.0, 100.0, 1.0);
        run(&mut f, &brush, Tool::Raise, &[Vec2::splat(40.0)], 10);
        run(&mut f, &brush, Tool::Lower, &[Vec2::splat(40.0)], 10);
        let (lo, hi) = f.min_max();
        assert!(lo.abs() < 1e-3 && hi.abs() < 1e-3);
    }

    #[test]
    fn brushes_stop_at_the_limits() {
        let brush = Brush {
            speed: 50.0,
            limits: Some(Limits {
                min_mm: -4.0,
                max_mm: 6.0,
            }),
            ..Default::default()
        };
        let mut f = Heightfield::flat(100.0, 100.0, 1.0);
        run(&mut f, &brush, Tool::Raise, &[Vec2::splat(30.0)], 20);
        run(&mut f, &brush, Tool::Lower, &[Vec2::splat(70.0)], 20);
        assert_eq!(f.min_max(), (-4.0, 6.0));
    }

    #[test]
    fn a_fast_stroke_leaves_no_gap() {
        let brush = Brush {
            radius_mm: 8.0,
            ..Default::default()
        };
        let mut f = Heightfield::flat(200.0, 100.0, 1.0);
        let mut history = History::default();
        let mut s = Stroke::begin(&f, &mut history, Vec2::new(20.0, 50.0));
        s.advance(
            &mut f,
            &mut history,
            &brush,
            Tool::Raise,
            Vec2::new(180.0, 50.0),
            0.016,
        );
        let ridge: Vec<f32> = (30..170).map(|x| f.get(x, 50)).collect();
        let (lo, hi) = ridge
            .iter()
            .fold((f32::MAX, 0.0f32), |(a, b), &v| (a.min(v), b.max(v)));
        assert!(lo > 0.8 * hi, "{lo} {hi}");
    }

    #[test]
    fn smoothing_reduces_noise_and_keeps_the_mean() {
        let (cols, rows) = (101, 101);
        let noise = (0..cols * rows)
            .map(|i| if (i * 7919) % 13 < 6 { 1.0 } else { -1.0 })
            .collect();
        let mut f = Heightfield::from_data(cols, rows, 1.0, noise);
        let brush = Brush {
            radius_mm: 30.0,
            force: 1.0,
            falloff: Falloff::Hard,
            ..Default::default()
        };
        run(&mut f, &brush, Tool::Smooth, &[Vec2::splat(50.0)], 30);
        for x in 40..60 {
            assert!(f.get(x, 50).abs() < 0.3, "{}", f.get(x, 50));
        }
        assert_eq!(f.get(0, 0).abs(), 1.0);
    }

    #[test]
    fn a_wide_brush_does_not_shift_or_bend_a_slope() {
        // À cette taille, le flou passe par la grille réduite.
        let data = (0..601 * 601)
            .map(|i| (i % 601) as f32 * 0.05 + (i / 601) as f32 * 0.02)
            .collect();
        let mut f = Heightfield::from_data(601, 601, 0.2, data);
        let brush = Brush {
            radius_mm: 40.0,
            force: 1.0,
            falloff: Falloff::Hard,
            ..Default::default()
        };
        run(&mut f, &brush, Tool::Smooth, &[Vec2::splat(60.0)], 30);
        for i in 200..400 {
            let expected = i as f32 * 0.07;
            assert!((f.get(i, i) - expected).abs() < 0.01, "{i}");
        }
    }

    #[test]
    fn smoothing_leaves_a_flat_terrain_unchanged() {
        let mut f = Heightfield::from_data(101, 101, 1.0, vec![7.25; 101 * 101]);
        run(
            &mut f,
            &Brush::default(),
            Tool::Smooth,
            &[Vec2::ZERO, Vec2::splat(100.0)],
            5,
        );
        let (lo, hi) = f.min_max();
        assert!((lo - 7.25).abs() < 1e-4 && (hi - 7.25).abs() < 1e-4);
    }

    #[test]
    fn flattening_reaches_the_height_of_the_first_click() {
        let data = (0..101 * 101).map(|i| (i % 101) as f32 * 0.1).collect();
        let mut f = Heightfield::from_data(101, 101, 1.0, data);
        let brush = Brush {
            radius_mm: 20.0,
            force: 1.0,
            falloff: Falloff::Hard,
            ..Default::default()
        };
        run(&mut f, &brush, Tool::Flatten, &[Vec2::splat(50.0)], 60);
        assert!((f.get(40, 50) - 5.0).abs() < 0.01);
        assert!((f.get(60, 50) - 5.0).abs() < 0.01);
    }

    #[test]
    fn strokes_outside_the_terrain_are_harmless() {
        let mut f = Heightfield::flat(100.0, 100.0, 1.0);
        run(
            &mut f,
            &Brush::default(),
            Tool::Raise,
            &[Vec2::splat(-60.0), Vec2::splat(400.0)],
            3,
        );
        run(
            &mut f,
            &Brush::default(),
            Tool::Smooth,
            &[Vec2::new(-10.0, 105.0)],
            3,
        );
    }

    #[test]
    fn a_stroke_is_undone_in_one_step() {
        let mut f = Heightfield::flat(100.0, 100.0, 0.5);
        let mut h = History::default();
        let mut s = Stroke::begin(&f, &mut h, Vec2::splat(20.0));
        for i in 0..20 {
            let to = Vec2::splat(20.0 + i as f32 * 3.0);
            s.advance(&mut f, &mut h, &Brush::default(), Tool::Raise, to, 0.016);
        }
        h.commit();
        h.undo(&mut f);
        assert!(f.data().iter().all(|&v| v == 0.0));
        assert!(!h.can_undo());
    }
}
