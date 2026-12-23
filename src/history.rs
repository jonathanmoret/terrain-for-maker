//! Annulation et rétablissement. Une étape garde les seules tuiles modifiées
//! de la couche sculptée, la couche d'éléments et les limites si elles ont
//! changé.

use crate::elements::Layer;
use crate::heightfield::{Heightfield, Rect, TILE};
use crate::limits::Limits;
use std::collections::{HashMap, VecDeque};

/// Mémoire maximale gardée pour l'annulation.
const DEFAULT_BUDGET_BYTES: usize = 1 << 30;

#[derive(Default)]
pub struct Step {
    pub tiles: HashMap<(usize, usize), Vec<f32>>,
    pub layer: Option<Layer>,
    /// Limites d'avant, si l'étape les a changées.
    pub limits: Option<Option<Limits>>,
}

impl Step {
    fn bytes(&self) -> usize {
        self.tiles.values().map(|t| t.len() * 4).sum()
    }

    /// Mémorise une zone, sauf les tuiles qui le sont déjà. `data` a les
    /// dimensions du terrain.
    pub fn record(&mut self, field: &Heightfield, data: &[f32], rect: Rect) {
        for ty in rect.y0 / TILE..rect.y1.div_ceil(TILE) {
            for tx in rect.x0 / TILE..rect.x1.div_ceil(TILE) {
                self.tiles.entry((tx, ty)).or_insert_with(|| {
                    let r = field.tile_rect(tx, ty);
                    (r.y0..r.y1)
                        .flat_map(|y| &data[y * field.cols() + r.x0..y * field.cols() + r.x1])
                        .copied()
                        .collect()
                });
            }
        }
    }
}

pub struct History {
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    /// Étape en cours. Ses tuiles contiennent le relief visible d'avant.
    pub current: Option<Step>,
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

    /// Mémorise une zone du relief visible avant sa modification.
    pub fn record(&mut self, field: &Heightfield, rect: Rect) {
        if let Some(step) = &mut self.current {
            step.record(field, field.data(), rect);
        }
    }

    pub fn push(&mut self, step: Step) {
        self.push_undo(step);
        self.redo.clear();
    }

    pub fn push_undo(&mut self, step: Step) {
        self.undo.push_back(step);
        let mut total: usize = self.undo.iter().map(Step::bytes).sum();
        // La dernière étape reste toujours annulable, quelle que soit sa taille.
        while total > self.budget && self.undo.len() > 1 {
            total -= self.undo.pop_front().map_or(0, |s| s.bytes());
        }
    }

    pub fn push_redo(&mut self, step: Step) {
        self.redo.push(step);
    }

    pub fn pop_undo(&mut self) -> Option<Step> {
        self.undo.pop_back()
    }

    pub fn pop_redo(&mut self) -> Option<Step> {
        self.redo.pop()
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

    #[test]
    fn memory_budget_drops_the_oldest_steps() {
        let field = Heightfield::flat(100.0, 100.0, 1.0);
        let mut history = History::with_budget(TILE * TILE * 4 * 2);
        for _ in 0..5 {
            let mut step = Step::default();
            step.record(&field, field.data(), field.tile_rect(0, 0));
            history.push(step);
        }
        assert_eq!(history.undo.len(), 2);
    }
}
