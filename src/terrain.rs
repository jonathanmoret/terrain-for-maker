//! Le terrain modifiable : une couche sculptée au pinceau, une couche
//! d'éléments, et le relief visible qui les réunit.

use crate::brush::{self, Brush, Stroke, Tool};
use crate::elements::{Layer, Scratch};
use crate::heightfield::{Heightfield, Rect, accumulate};
use crate::history::{History, Step};
use crate::limits::Limits;
use glam::Vec2;
use rayon::prelude::*;

pub struct Terrain {
    /// Le relief visible, toujours à jour.
    field: Heightfield,
    /// Hauteurs sans les éléments, aux dimensions de `field`.
    sculpt: Vec<f32>,
    layer: Layer,
    limits: Option<Limits>,
    history: History,
}

impl Terrain {
    pub fn flat(width_mm: f32, depth_mm: f32, spacing: f32) -> Self {
        Self::new(
            Heightfield::flat(width_mm, depth_mm, spacing),
            Layer::default(),
            None,
        )
    }

    /// `sculpted` contient la seule couche sculptée.
    pub fn new(sculpted: Heightfield, layer: Layer, limits: Option<Limits>) -> Self {
        let mut terrain = Self {
            sculpt: sculpted.data().to_vec(),
            field: sculpted,
            layer,
            limits,
            history: History::default(),
        };
        if !terrain.layer.elements.is_empty() {
            terrain.compose(terrain.field.full_rect());
        }
        terrain
    }

    pub fn field(&self) -> &Heightfield {
        &self.field
    }

    pub fn sculpt(&self) -> &[f32] {
        &self.sculpt
    }

    pub fn layer(&self) -> &Layer {
        &self.layer
    }

    pub fn limits(&self) -> Option<Limits> {
        self.limits
    }

    /// Change les limites. Elles retiennent aussi les éléments : le relief peut
    /// donc changer là où ils agissent.
    pub fn set_limits(&mut self, limits: Option<Limits>) -> Option<Rect> {
        self.commit();
        self.limits = limits;
        let empty = Layer::default();
        let dirty = self.layer.difference(&empty, &self.field)?;
        self.compose(dirty);
        Some(dirty)
    }

    // --- Pinceaux ---------------------------------------------------------

    pub fn begin_stroke(&mut self, at: Vec2) -> Stroke {
        self.begin();
        Stroke::new(&self.field, at)
    }

    pub fn advance(
        &mut self,
        stroke: &mut Stroke,
        brush: &Brush,
        tool: Tool,
        to: Vec2,
        dt: f32,
    ) -> Option<Rect> {
        let brush = Brush {
            limits: self.limits,
            ..*brush
        };
        stroke.advance(&mut self.field, &mut self.history, &brush, tool, to, dt)
    }

    /// Trace une pente entre deux points, en une étape annulable.
    pub fn ramp(&mut self, brush: &Brush, a: Vec2, b: Vec2) -> Option<Rect> {
        self.begin();
        let brush = Brush {
            limits: self.limits,
            ..*brush
        };
        let dirty = brush::ramp(&mut self.field, &mut self.history, &brush, a, b);
        self.commit();
        dirty
    }

    /// Modifie tout le relief visible en une étape annulable. `edit` reçoit
    /// ce relief. Les limites de hauteur s'appliquent ensuite.
    pub fn edit_all(&mut self, edit: impl FnOnce(&mut Heightfield)) -> Option<Rect> {
        self.begin();
        let rect = self.field.full_rect();
        self.history.record(&self.field, rect);
        let before = self.limits.map(|l| (l, self.field.data().to_vec()));
        edit(&mut self.field);
        if let Some((limits, before)) = before {
            self.field
                .data_mut()
                .par_iter_mut()
                .zip(&before)
                .for_each(|(h, b)| *h = limits.hold(*b, *h));
        }
        self.field.refresh_bounds(rect);
        self.commit().then_some(rect)
    }

    /// Remplace la couche sculptée. Les éléments restent en place par-dessus,
    /// sauf si `clear` les retire.
    pub fn replace_sculpt(&mut self, heights: Vec<f32>, clear: bool) -> Option<Rect> {
        assert_eq!(heights.len(), self.sculpt.len());
        self.commit();
        let rect = self.field.full_rect();
        let mut step = Step::default();
        step.record(&self.field, &self.sculpt, rect);
        self.sculpt = heights;
        if clear && !self.layer.elements.is_empty() {
            step.layer = Some(self.layer.clone());
            self.layer.elements.clear();
        }
        self.compose(rect);
        self.history.push(step);
        Some(rect)
    }

    /// Interpole toutes les hauteurs : le point bas du terrain arrive au
    /// minimum de `target` et son point haut au maximum. Les éléments suivent,
    /// et une limite qui empêcherait d'atteindre ces hauteurs se déplace. Sans
    /// effet sur un terrain plat.
    pub fn remap(&mut self, target: Limits) -> Option<Rect> {
        self.commit();
        let (lo, hi) = self.field.min_max();
        if hi - lo < 1e-4 {
            return None;
        }
        let rect = self.field.full_rect();
        let mut step = Step::default();
        step.record(&self.field, &self.sculpt, rect);
        let scale = (target.max_mm - target.min_mm) / (hi - lo);
        self.sculpt
            .par_iter_mut()
            .for_each(|h| *h = target.min_mm + (*h - lo) * scale);
        if !self.layer.elements.is_empty() {
            step.layer = Some(self.layer.clone());
            for e in &mut self.layer.elements {
                e.effect.scale(scale);
            }
        }
        let limits = self.limits.map(|l| limits_after(l, (lo, hi), target));
        if limits != self.limits {
            step.limits = Some(self.limits);
            self.limits = limits;
        }
        self.compose(rect);
        self.history.push(step);
        Some(rect)
    }

    // --- Éléments ---------------------------------------------------------

    /// Modifie les éléments dans l'étape en cours, ouverte au besoin. Appeler
    /// ensuite [`Self::commit`] à la fin du geste.
    pub fn edit_layer(&mut self, edit: impl FnOnce(&mut Layer)) -> Option<Rect> {
        if self
            .history
            .current
            .as_ref()
            .is_none_or(|s| s.layer.is_none())
        {
            self.begin();
            if let Some(step) = &mut self.history.current {
                step.layer = Some(self.layer.clone());
            }
        }
        let before = self.layer.clone();
        edit(&mut self.layer);
        let dirty = before.difference(&self.layer, &self.field)?;
        self.compose(dirty);
        Some(dirty)
    }

    // --- Historique -------------------------------------------------------

    fn begin(&mut self) {
        self.commit();
        self.history.current = Some(Step::default());
    }

    /// Termine l'étape en cours. Renvoie `true` si elle a changé le terrain.
    pub fn commit(&mut self) -> bool {
        let Some(mut step) = self.history.current.take() else {
            return false;
        };
        if step.layer.as_ref() == Some(&self.layer) {
            step.layer = None;
        }
        if step.tiles.is_empty() && step.layer.is_none() {
            return false;
        }
        self.absorb(&mut step);
        self.history.push(step);
        true
    }

    /// Reporte dans la couche sculptée ce que le geste a changé dans le relief
    /// visible, et garde dans l'étape l'ancienne couche sculptée.
    fn absorb(&mut self, step: &mut Step) {
        let cols = self.field.cols();
        let mut tiles: Vec<_> = step.tiles.iter_mut().collect();
        // Par paquets, pour borner la mémoire utilisée.
        for batch in tiles.chunks_mut(256) {
            let updates: Vec<(Rect, Vec<f32>)> = batch
                .par_iter_mut()
                .map(|(tile, saved)| {
                    let (tx, ty) = **tile;
                    let rect = self.field.tile_rect(tx, ty);
                    let sampler = self.layer.sampler(&self.field, rect);
                    let w = rect.width();
                    let mut points = vec![0.0; w];
                    let mut scratch = Scratch::default();
                    let mut updated = Vec::with_capacity(saved.len());
                    for (line, y) in saved.chunks_mut(w).zip(rect.y0..) {
                        let at = y * cols + rect.x0;
                        if !sampler.is_empty() {
                            sampler.row(&mut scratch, rect.x0, y, &mut points);
                        }
                        for (k, before) in line.iter_mut().enumerate() {
                            let (now, old) = (self.field.data()[at + k], self.sculpt[at + k]);
                            updated.push(if now == *before { old } else { now - points[k] });
                            *before = old;
                        }
                    }
                    (rect, updated)
                })
                .collect();
            for (rect, updated) in updates {
                for (line, y) in updated.chunks(rect.width()).zip(rect.y0..) {
                    self.sculpt[y * cols + rect.x0..y * cols + rect.x1].copy_from_slice(line);
                }
            }
        }
    }

    pub fn undo(&mut self) -> Option<Rect> {
        self.commit();
        let mut step = self.history.pop_undo()?;
        let dirty = self.swap(&mut step);
        self.history.push_redo(step);
        dirty
    }

    pub fn redo(&mut self) -> Option<Rect> {
        self.commit();
        let mut step = self.history.pop_redo()?;
        let dirty = self.swap(&mut step);
        self.history.push_undo(step);
        dirty
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Échange l'état enregistré et l'état actuel.
    fn swap(&mut self, step: &mut Step) -> Option<Rect> {
        let mut dirty = None;
        let cols = self.field.cols();
        for (&(tx, ty), saved) in &mut step.tiles {
            let rect = self.field.tile_rect(tx, ty);
            for (line, y) in saved.chunks_mut(rect.width()).zip(rect.y0..) {
                line.swap_with_slice(&mut self.sculpt[y * cols + rect.x0..y * cols + rect.x1]);
            }
            accumulate(&mut dirty, Some(rect));
        }
        if let Some(layer) = &mut step.layer {
            accumulate(&mut dirty, layer.difference(&self.layer, &self.field));
            std::mem::swap(layer, &mut self.layer);
        }
        if let Some(limits) = &mut step.limits {
            std::mem::swap(limits, &mut self.limits);
        }
        if let Some(rect) = dirty {
            self.compose(rect);
        }
        dirty
    }

    /// Recalcule le relief visible dans une zone.
    fn compose(&mut self, rect: Rect) {
        let sampler = self.layer.sampler(&self.field, rect);
        let (cols, limits, sculpt) = (self.field.cols(), self.limits, &self.sculpt);
        self.field.data_mut()[rect.y0 * cols..rect.y1 * cols]
            .par_chunks_mut(cols)
            .with_min_len(16)
            .enumerate()
            .for_each_init(
                || (vec![0.0; rect.width()], Scratch::default()),
                |(points, scratch), (i, line)| {
                    let y = rect.y0 + i;
                    let base = &sculpt[y * cols + rect.x0..y * cols + rect.x1];
                    let out = &mut line[rect.x0..rect.x1];
                    if sampler.is_empty() {
                        out.copy_from_slice(base);
                        return;
                    }
                    sampler.row(scratch, rect.x0, y, points);
                    for ((h, &b), &p) in out.iter_mut().zip(base).zip(points.iter()) {
                        *h = match limits {
                            Some(l) if p != 0.0 => l.hold(b, b + p),
                            _ => b + p,
                        };
                    }
                },
            );
        self.field.refresh_bounds(rect);
    }
}

/// Limites à garder quand le relief passe de `range` à `target`. Une limite
/// se déplace si le relief la dépasserait, ou si elle retenait déjà un sommet
/// ou un creux : il doit s'arrêter à la même forme.
pub fn limits_after(limits: Limits, range: (f32, f32), target: Limits) -> Limits {
    const NEAR: f32 = 1e-3;
    let held_low = range.0 <= limits.min_mm + NEAR;
    let held_high = range.1 >= limits.max_mm - NEAR;
    Limits {
        min_mm: if held_low || target.min_mm < limits.min_mm {
            target.min_mm
        } else {
            limits.min_mm
        },
        max_mm: if held_high || target.max_mm > limits.max_mm {
            target.max_mm
        } else {
            limits.max_mm
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elements::{Bump, Combine, Curve, Effect, Element, Origin};

    fn hill(x: f32, y: f32, height_mm: f32) -> Element {
        Element {
            origin: Origin::Point([x, y]),
            effect: Effect::Bump(Bump {
                height_mm,
                radius_mm: 30.0,
                curve: Curve::Soft,
            }),
        }
    }

    fn paint(t: &mut Terrain, tool: Tool, at: Vec2) {
        let brush = Brush::default();
        let mut s = t.begin_stroke(at);
        for _ in 0..30 {
            t.advance(&mut s, &brush, tool, at, 1.0 / 30.0);
        }
        assert!(t.commit());
    }

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    #[test]
    fn removing_a_point_leaves_the_brush_work_intact() {
        let at = Vec2::new(55.0, 50.0);
        let mut brushed = Terrain::flat(100.0, 100.0, 1.0);
        paint(&mut brushed, Tool::Raise, at);

        let mut t = Terrain::flat(100.0, 100.0, 1.0);
        t.edit_layer(|l| l.elements.push(hill(50.0, 50.0, 20.0)));
        t.commit();
        paint(&mut t, Tool::Raise, at);
        assert!((t.field().get(50, 50) - 20.0) > 1.0);
        t.edit_layer(|l| l.elements.clear());
        t.commit();
        assert!(close(t.field().data(), brushed.field().data()));
    }

    #[test]
    fn undo_goes_back_through_points_and_brushes() {
        let mut t = Terrain::flat(100.0, 100.0, 1.0);
        let mut states = vec![t.field().data().to_vec()];
        paint(&mut t, Tool::Raise, Vec2::splat(40.0));
        states.push(t.field().data().to_vec());
        t.edit_layer(|l| l.elements.push(hill(50.0, 50.0, 20.0)));
        t.edit_layer(|l| l.elements[0].origin = Origin::Point([60.0, 50.0]));
        t.commit();
        states.push(t.field().data().to_vec());
        paint(&mut t, Tool::Smooth, Vec2::splat(55.0));
        states.push(t.field().data().to_vec());
        for i in (0..3).rev() {
            assert!(t.undo().is_some());
            assert!(close(t.field().data(), &states[i]), "{i}");
        }
        assert!(t.undo().is_none());
        assert!(t.layer().elements.is_empty());
        for state in &states[1..] {
            t.redo();
            assert!(close(t.field().data(), state));
        }
        assert!(!t.can_redo());
    }

    #[test]
    fn an_unchanged_layer_makes_no_step() {
        let mut t = Terrain::flat(100.0, 100.0, 1.0);
        t.edit_layer(|_| {});
        assert!(!t.commit());
        assert!(!t.can_undo());
    }

    #[test]
    fn a_new_edit_clears_redo() {
        let mut t = Terrain::flat(100.0, 100.0, 1.0);
        paint(&mut t, Tool::Raise, Vec2::splat(40.0));
        t.undo();
        assert_eq!(t.field().min_max(), (0.0, 0.0));
        paint(&mut t, Tool::Raise, Vec2::splat(20.0));
        assert!(!t.can_redo());
    }

    #[test]
    fn points_respect_the_limits_and_come_back_without_them() {
        let limits = Limits {
            min_mm: -5.0,
            max_mm: 12.0,
        };
        let mut t = Terrain::flat(100.0, 100.0, 1.0);
        t.set_limits(Some(limits));
        t.edit_layer(|l| l.elements.push(hill(30.0, 30.0, 20.0)));
        t.edit_layer(|l| l.elements.push(hill(70.0, 70.0, -20.0)));
        t.commit();
        assert_eq!(t.field().min_max(), (-5.0, 12.0));
        // Un coup de pinceau au sommet retenu agit tout de suite.
        paint(&mut t, Tool::Lower, Vec2::splat(30.0));
        assert!(t.field().get(30, 30) < 5.0);
        t.undo();
        assert!(t.set_limits(None).is_some());
        assert_eq!(t.field().min_max(), (-20.0, 20.0));
    }

    #[test]
    fn remapping_moves_points_too_and_is_undone() {
        let mut t = Terrain::flat(100.0, 100.0, 1.0);
        t.edit_layer(|l| l.elements.push(hill(50.0, 50.0, 20.0)));
        t.commit();
        let before = t.field().data().to_vec();
        let limits = Limits {
            min_mm: -5.0,
            max_mm: 30.0,
        };
        t.remap(limits);
        let (lo, hi) = t.field().min_max();
        assert!((lo + 5.0).abs() < 1e-4 && (hi - 30.0).abs() < 1e-4);
        let Effect::Bump(bump) = t.layer().elements[0].effect else {
            panic!("bosse attendue");
        };
        assert!((bump.height_mm - 35.0).abs() < 1e-4);
        t.undo();
        assert!(close(t.field().data(), &before));
        let mut flat = Terrain::flat(100.0, 100.0, 1.0);
        assert!(flat.remap(limits).is_none());
    }

    #[test]
    fn remapping_is_linear_everywhere() {
        // De -8 à 10 mm vers 0 à 40 mm.
        let data = (0..101 * 101)
            .map(|i| -8.0 + 18.0 * (i % 101) as f32 / 100.0)
            .collect();
        let field = Heightfield::from_data(101, 101, 1.0, data);
        let mut t = Terrain::new(field, Layer::default(), None);
        t.remap(Limits {
            min_mm: 0.0,
            max_mm: 40.0,
        });
        for x in 0..101 {
            assert!((t.field().get(x, 7) - 0.4 * x as f32).abs() < 1e-4);
        }
    }

    #[test]
    fn remapping_reaches_its_target_despite_the_limits() {
        let limits = |min_mm, max_mm| Limits { min_mm, max_mm };
        for (start, target, after) in [
            // Un sommet retenu par la limite garde sa forme.
            (limits(-5.0, 10.0), limits(0.0, 6.0), limits(-5.0, 6.0)),
            // Le relief dépasserait les limites.
            (limits(-5.0, 30.0), limits(-9.0, 50.0), limits(-9.0, 50.0)),
            // Rien ne gêne : les limites restent.
            (limits(-5.0, 30.0), limits(1.0, 25.0), limits(-5.0, 30.0)),
        ] {
            let mut t = Terrain::flat(100.0, 100.0, 1.0);
            t.set_limits(Some(start));
            t.edit_layer(|l| l.elements.push(hill(50.0, 50.0, 20.0)));
            t.commit();
            let before = t.field().data().to_vec();
            let (lo, hi) = t.field().min_max();
            t.remap(target);
            assert_eq!(t.limits(), Some(after));
            let scale = (target.max_mm - target.min_mm) / (hi - lo);
            let expected: Vec<f32> = before
                .iter()
                .map(|h| target.min_mm + (h - lo) * scale)
                .collect();
            assert!(close(t.field().data(), &expected));
            t.undo();
            assert_eq!(t.limits(), Some(start));
            assert!(close(t.field().data(), &before));
            t.redo();
            assert_eq!(t.limits(), Some(after));
            assert!(close(t.field().data(), &expected));
        }
    }

    #[test]
    fn whole_terrain_edits_respect_limits_and_points() {
        let mut t = Terrain::flat(100.0, 100.0, 1.0);
        t.set_limits(Some(Limits {
            min_mm: -5.0,
            max_mm: 22.0,
        }));
        t.edit_layer(|l| l.elements.push(hill(50.0, 50.0, 20.0)));
        t.commit();
        t.edit_all(|f| f.data_mut().iter_mut().for_each(|h| *h += 4.0));
        assert_eq!(t.field().min_max(), (4.0, 22.0));
        t.undo();
        assert_eq!(t.field().min_max(), (0.0, 20.0));
    }

    #[test]
    fn replacing_the_sculpted_layer_keeps_the_points() {
        let mut t = Terrain::flat(100.0, 100.0, 1.0);
        t.edit_layer(|l| {
            l.elements.push(hill(50.0, 50.0, 20.0));
            l.combine = Combine::Strongest;
        });
        t.commit();
        t.replace_sculpt(vec![3.0; 101 * 101], false);
        assert_eq!((t.field().get(0, 0), t.field().get(50, 50)), (3.0, 23.0));
        t.undo();
        t.replace_sculpt(vec![3.0; 101 * 101], true);
        assert_eq!(t.field().min_max(), (3.0, 3.0));
        t.undo();
        assert_eq!((t.field().get(0, 0), t.field().get(50, 50)), (0.0, 20.0));
    }
}
