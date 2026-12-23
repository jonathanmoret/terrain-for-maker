// Pas de console derrière la fenêtre sous Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use terrain_for_maker::app::EditorApp;

fn main() -> eframe::Result {
    // Un projet peut être ouvert depuis l'explorateur de fichiers.
    let file = std::env::args_os().nth(1).map(Into::into);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([800.0, 540.0]),
        depth_buffer: 32,
        multisampling: 4,
        ..Default::default()
    };
    eframe::run_native(
        "Terrain for Maker",
        options,
        Box::new(move |cc| Ok(Box::new(EditorApp::new(cc, file)?))),
    )
}
