//! Vérifie un paquet installé sans personne devant l'écran : l'application
//! s'ouvre, enregistre une image de sa fenêtre, puis se ferme.

use super::EditorApp;
use eframe::egui;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Variable d'environnement qui contient le chemin de l'image à écrire.
pub const VARIABLE: &str = "TERRAIN_CAPTURE";

pub struct Capture {
    app: EditorApp,
    path: Option<PathBuf>,
    frames: u32,
}

impl Capture {
    pub fn new(app: EditorApp, path: PathBuf) -> Self {
        Self {
            app,
            path: Some(path),
            frames: 0,
        }
    }
}

impl eframe::App for Capture {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.app.ui(ui, frame);
        // Les premières images servent à placer la fenêtre et l'interface.
        self.frames += 1;
        let ctx = ui.ctx().clone();
        if self.frames >= 20
            && let Some(path) = self.path.take()
        {
            if let Some(error) = &self.app.error {
                eprintln!("{error}");
                std::process::exit(1);
            }
            ctx.clone().request_screenshot(move |image| {
                if let Err(error) = write(&path, &image) {
                    eprintln!("{} : {error}", path.display());
                    std::process::exit(1);
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx.request_repaint();
            });
        }
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    }
}

fn write(path: &Path, image: &egui::ColorImage) -> Result<(), Box<dyn std::error::Error>> {
    let [width, height] = image.resolution();
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut png = png::Encoder::new(file, width as u32, height as u32);
    png.set_color(png::ColorType::Rgba);
    let mut png = png.write_header()?;
    png.write_image_data(image.as_raw())?;
    png.finish()?;
    Ok(())
}
