//! Éditeur de terrain pour makers.
//!
//! Le cœur (relief, pinceaux, historique, projet, export) ne dépend ni de la
//! fenêtre ni de la carte graphique : il se teste sans écran.

pub mod app;
pub mod brush;
pub mod camera;
pub mod heightfield;
pub mod history;
pub mod limits;
pub mod project;
pub mod render;
pub mod stl;
