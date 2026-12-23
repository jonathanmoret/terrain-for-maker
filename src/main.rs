// Pas de console derrière la fenêtre sous Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use terrain_for_maker::app::EditorApp;
use terrain_for_maker::app::capture::{self, Capture};

fn main() -> eframe::Result {
    // Un projet peut être ouvert depuis l'explorateur de fichiers.
    let file = std::env::args_os().nth(1).map(Into::into);
    let capture = std::env::var_os(capture::VARIABLE);
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../paquets/icone.png"))
        .expect("l'icône est une image PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            // Sous Linux, relie la fenêtre à son lanceur.
            .with_app_id("terrain-for-maker")
            .with_icon(icon)
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([800.0, 540.0]),
        depth_buffer: 32,
        multisampling: 4,
        ..Default::default()
    };
    eframe::run_native(
        "Terrain for Maker",
        options,
        Box::new(move |cc| {
            let app = EditorApp::new(cc, file)?;
            Ok(match capture {
                Some(path) => Box::new(Capture::new(app, path.into())),
                None => Box::new(app),
            })
        }),
    )
}
