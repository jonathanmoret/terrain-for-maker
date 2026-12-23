//! Annulation et rétablissement, par copie des seules tuiles modifiées.

use crate::heightfield::{Heightfield, Rect, TILE, accumulate};
use std::collections::{HashMap, VecDeque};

/// Mémoire maximale gardée pour l'annulation.
const DEFAULT_BUDGET_BYTES: usize = 1 << 30;

#[derive(Default)]
struct Step {
    tiles: HashMap<(usize, usize), Vec<f32>>,
}

impl Step {
    fn bytes(&self) -> usize {
        self.tiles.values().map(|t| t.len() * 4).sum()
    }

    /// Échange le contenu enregistré et celui du terrain. Appliquer deux fois
    /// la même étape ramène donc à l'état de départ.
    fn swap(&mut self, field: &mut Heightfield) -> Option<Rect> {
        let mut dirty = None;
        let cols = field.cols();
        for (&(tx, ty), saved) in &mut self.tiles {
            let rect = field.tile_rect(tx, ty);
            for (line, y) in saved.chunks_mut(rect.width()).zip(rect.y0..) {
                line.swap_with_slice(&mut field.data_mut()[y * cols + rect.x0..y * cols + rect.x1]);
            }
            accumulate(&mut dirty, Some(rect));
        }
        if let Some(rect) = dirty {
            field.refresh_bounds(rect);
        }
        dirty
    }
}

pub struct History {
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    current: Option<Step>,
    budget: usize,
}

impl Default for History {
    fn default() -> Self {
        Self::with_budget(DEFAULT_BUDGET_BYTES)
    }
}

impl History {
    pub fn with_budget(budget: usize) -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            current: None,
            budget,
        }
    }

    /// Commence une étape. Tout ce qui suit s'annule d'un seul coup.
    pub fn begin(&mut self) {
        self.commit();
        self.current = Some(Step::default());
    }

    /// Mémorise une zone avant sa modification.
    pub fn record(&mut self, field: &Heightfield, rect: Rect) {
        let Some(step) = &mut self.current else {
            return;
        };
        for ty in rect.y0 / TILE..rect.y1.div_ceil(TILE) {
            for tx in rect.x0 / TILE..rect.x1.div_ceil(TILE) {
                step.tiles.entry((tx, ty)).or_insert_with(|| {
                    let r = field.tile_rect(tx, ty);
                    (r.y0..r.y1)
                        .flat_map(|y| {
                            &field.data()[y * field.cols() + r.x0..y * field.cols() + r.x1]
                        })
                        .copied()
                        .collect()
                });
            }
        }
    }

    /// Termine l'étape en cours. Renvoie `true` si elle a modifié le terrain.
    pub fn commit(&mut self) -> bool {
        let Some(step) = self.current.take().filter(|s| !s.tiles.is_empty()) else {
            return false;
        };
        self.undo.push_back(step);
        self.redo.clear();
        let mut total: usize = self.undo.iter().map(Step::bytes).sum();
        // La dernière étape reste toujours annulable, quelle que soit sa taille.
        while total > self.budget && self.undo.len() > 1 {
            total -= self.undo.pop_front().map_or(0, |s| s.bytes());
        }
        true
    }

    pub fn undo(&mut self, field: &mut Heightfield) -> Option<Rect> {
        self.commit();
        let mut step = self.undo.pop_back()?;
        let dirty = step.swap(field);
        self.redo.push(step);
        dirty
    }

    pub fn redo(&mut self, field: &mut Heightfield) -> Option<Rect> {
        let mut step = self.redo.pop()?;
        let dirty = step.swap(field);
        self.undo.push_back(step);
        dirty
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint(field: &mut Heightfield, history: &mut History, rect: Rect, value: f32) {
        history.begin();
        history.record(field, rect);
        let cols = field.cols();
        for y in rect.y0..rect.y1 {
            field.data_mut()[y * cols + rect.x0..y * cols + rect.x1].fill(value);
        }
        field.refresh_bounds(rect);
        assert!(history.commit());
    }

    #[test]
    fn undo_and_redo_restore_exact_states() {
        let mut f = Heightfield::flat(150.0, 130.0, 1.0);
        let mut h = History::default();
        let states = [
            f.data().to_vec(),
            {
                paint(
                    &mut f,
                    &mut h,
                    Rect {
                        x0: 50,
                        y0: 60,
                        x1: 151,
                        y1: 131,
                    },
                    3.0,
                );
                f.data().to_vec()
            },
            {
                paint(
                    &mut f,
                    &mut h,
                    Rect {
                        x0: 0,
                        y0: 0,
                        x1: 70,
                        y1: 70,
                    },
                    -2.0,
                );
                f.data().to_vec()
            },
        ];
        assert!(h.undo(&mut f).is_some());
        assert_eq!(f.data(), states[1]);
        h.undo(&mut f);
        assert_eq!(f.data(), states[0]);
        assert_eq!(f.min_max(), (0.0, 0.0));
        assert!(h.undo(&mut f).is_none());
        h.redo(&mut f);
        h.redo(&mut f);
        assert_eq!(f.data(), states[2]);
        assert!(!h.can_redo());
    }

    #[test]
    fn a_new_edit_clears_redo_and_empty_steps_are_dropped() {
        let mut f = Heightfield::flat(100.0, 100.0, 1.0);
        let mut h = History::default();
        let r = Rect {
            x0: 0,
            y0: 0,
            x1: 5,
            y1: 5,
        };
        paint(&mut f, &mut h, r, 1.0);
        h.undo(&mut f);
        paint(&mut f, &mut h, r, 2.0);
        assert!(!h.can_redo());
        h.begin();
        assert!(!h.commit());
    }

    #[test]
    fn memory_budget_drops_the_oldest_steps() {
        let mut f = Heightfield::flat(100.0, 100.0, 1.0);
        let tile = TILE * TILE * 4;
        let mut h = History::with_budget(tile * 2);
        for i in 0..5 {
            paint(
                &mut f,
                &mut h,
                Rect {
                    x0: 0,
                    y0: 0,
                    x1: 5,
                    y1: 5,
                },
                i as f32,
            );
        }
        assert_eq!(h.undo.len(), 2);
    }
}
