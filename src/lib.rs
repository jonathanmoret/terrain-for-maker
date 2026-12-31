//! Éditeur de terrain pour makers.
//!
//! Le cœur (relief, pinceaux, historique, projet, export) ne dépend ni de la
//! fenêtre ni de la carte graphique : il se teste sans écran.

pub mod app;
pub mod bezier;
pub mod brush;
pub mod camera;
pub mod contour;
pub mod drawing;
pub mod elements;
pub mod grid;
pub mod hatch;
pub mod heightfield;
pub mod heightmap;
pub mod history;
pub mod image;
pub mod layers;
pub mod limits;
pub mod noise;
pub mod project;
pub mod relief;
pub mod render;
pub mod stl;
pub mod surface;
pub mod terrain;
