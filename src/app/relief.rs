//! Mode « Relief » : opérations sur tout le terrain. Les plus longues tournent
//! en arrière-plan, derrière une fenêtre qui permet de les arrêter.

use super::{EditorApp, Message, RichText, length_slider, number, parse_number, percent_slider};
use crate::image::{Picture, Placement};
use crate::relief::{Eroded, Erosion, ErosionKind, Generator, Landscape, Progress, terraces};
use eframe::egui;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// Résultat d'un calcul. `None` s'il a été arrêté.
pub(super) enum Outcome {
    Generated(Option<Vec<f32>>),
    Eroded(Option<Eroded>),
    Read(Result<Import, String>),
    Imported(Vec<f32>),
}

struct Job {
    title: &'static str,
    progress: Arc<Progress>,
}

/// Image lue, en attente de ses réglages.
pub(super) struct Import {
    name: String,
    picture: Picture,
    placement: Placement,
    preview: egui::ColorImage,
    texture: Option<egui::TextureHandle>,
}

pub(super) struct Settings {
    generator: Generator,
    /// Ajoute le relief généré à l'existant au lieu de le remplacer.
    add: bool,
    terrace_mm: f32,
    sharp: f32,
    erosion: Erosion,
    /// Retire les points et les ondes quand un nouveau relief arrive.
    clear: bool,
    job: Option<Job>,
    import: Option<Import>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            generator: Generator::default(),
            add: false,
            terrace_mm: 3.0,
            sharp: 0.8,
            erosion: Erosion::default(),
            clear: false,
            job: None,
            import: None,
        }
    }
}

impl Settings {
    pub fn busy(&self) -> bool {
        self.job.is_some() || self.import.is_some()
    }
}

impl EditorApp {
    pub(super) fn relief_panel(&mut self, ui: &mut egui::Ui) {
        ui.strong("Générer un relief");
        let g = &mut self.relief.generator;
        ui.horizontal(|ui| {
            for (value, name) in [
                (Landscape::Mountains, "Montagnes"),
                (Landscape::Hills, "Collines"),
                (Landscape::Island, "Île"),
            ] {
                ui.selectable_value(&mut g.landscape, value, name);
            }
        });
        ui.label("Hauteur");
        length_slider(ui, &mut g.height_mm, 1.0..=200.0);
        ui.label("Taille des grandes formes");
        length_slider(ui, &mut g.size_mm, 10.0..=500.0);
        ui.label("Détails");
        percent_slider(ui, &mut g.detail, 0.0..=1.0);
        ui.horizontal(|ui| {
            ui.label("Variante");
            ui.add(egui::DragValue::new(&mut g.seed).range(1..=9999));
            if ui.button("Suivante").clicked() {
                g.seed = g.seed % 9999 + 1;
            }
        });
        ui.checkbox(&mut self.relief.add, "Ajouter au relief actuel");
        self.clear_checkbox(ui);
        if ui.button("Générer").clicked() {
            self.generate(ui.ctx());
        }

        ui.separator();
        ui.strong("Éroder");
        let e = &mut self.relief.erosion;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut e.kind, ErosionKind::Rain, "Pluie")
                .on_hover_text("Creuse des ravines et dépose des alluvions");
            ui.selectable_value(&mut e.kind, ErosionKind::Landslide, "Éboulement")
                .on_hover_text("Adoucit les pentes trop raides");
        });
        ui.label("Quantité");
        percent_slider(ui, &mut e.strength, 0.05..=1.0);
        if e.kind == ErosionKind::Landslide {
            ui.label("Pente maximale");
            ui.add(
                egui::Slider::new(&mut e.angle_deg, 5.0..=80.0)
                    .custom_parser(parse_number)
                    .fixed_decimals(0)
                    .suffix("°"),
            );
        }
        if ui.button("Éroder tout le terrain").clicked() {
            self.erode(ui.ctx());
        }

        ui.separator();
        ui.strong("Tailler en terrasses");
        ui.label("Hauteur d'une marche");
        length_slider(ui, &mut self.relief.terrace_mm, 0.2..=50.0);
        ui.label("Netteté");
        percent_slider(ui, &mut self.relief.sharp, 0.0..=1.0);
        if ui.button("Tailler tout le terrain").clicked() {
            self.end_stroke();
            let (step, sharp) = (self.relief.terrace_mm, self.relief.sharp);
            let dirty = self.project.terrain.edit_all(|f| terraces(f, step, sharp));
            self.changed(dirty);
        }

        ui.separator();
        ui.strong("Partir d'une image");
        if ui
            .button("Importer une image PNG…")
            .on_hover_text("Plus un point est clair, plus il est haut")
            .clicked()
        {
            self.choose_image(ui.ctx());
        }
    }

    fn clear_checkbox(&mut self, ui: &mut egui::Ui) {
        if !self.project.terrain.layer().elements.is_empty() {
            ui.checkbox(&mut self.relief.clear, "Retirer les points et les ondes");
        }
    }

    /// Lance un calcul sans figer la fenêtre.
    fn start_job(
        &mut self,
        ctx: &egui::Context,
        title: &'static str,
        work: impl FnOnce(&Progress) -> Outcome + Send + 'static,
    ) {
        self.end_stroke();
        let progress = Arc::new(Progress::default());
        self.relief.job = Some(Job {
            title,
            progress: progress.clone(),
        });
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Message::Job(work(&progress)));
            ctx.request_repaint();
        });
    }

    fn generate(&mut self, ctx: &egui::Context) {
        let generator = self.relief.generator;
        let field = self.project.terrain.field();
        let (cols, rows, spacing) = (field.cols(), field.rows(), field.spacing());
        self.start_job(ctx, "Création du relief", move |progress| {
            Outcome::Generated(generator.run(cols, rows, spacing, progress))
        });
    }

    fn erode(&mut self, ctx: &egui::Context) {
        let erosion = self.relief.erosion;
        let start = erosion.prepare(self.project.terrain.field());
        self.start_job(ctx, "Érosion du terrain", move |progress| {
            Outcome::Eroded(erosion.run(start, progress))
        });
    }

    pub(super) fn choose_image(&mut self, ctx: &egui::Context) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Importer une image")
            .add_filter("Image PNG", &["png"]);
        self.ask(ctx, dialog.pick_file(), Message::OpenImage);
    }

    pub(super) fn read_image(&mut self, ctx: &egui::Context, path: PathBuf) {
        // Le noir et le blanc arrivent aux limites, si elles sont réglées.
        let (black_mm, white_mm) = match self.project.terrain.limits() {
            Some(l) => (l.min_mm, l.max_mm),
            None => (0.0, 30.0),
        };
        self.start_job(ctx, "Lecture de l'image", move |_| {
            let picture = std::fs::File::open(&path)
                .map_err(Into::into)
                .and_then(|f| Picture::read(BufReader::new(f)));
            Outcome::Read(picture.map_err(|e| e.to_string()).map(|picture| {
                Import {
                    name: path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    preview: preview(&picture),
                    placement: Placement {
                        black_mm,
                        white_mm,
                        stretch: false,
                        smooth: if picture.bits == 8 { 1.0 } else { 0.0 },
                    },
                    picture,
                    texture: None,
                }
            }))
        });
    }

    pub(super) fn finish_job(&mut self, outcome: Outcome) {
        self.relief.job = None;
        let clear = self.relief.clear;
        match outcome {
            Outcome::Generated(None) | Outcome::Eroded(None) => {
                self.status = "Calcul arrêté, le terrain n'a pas changé.".into();
            }
            Outcome::Generated(Some(mut heights)) => {
                let terrain = &mut self.project.terrain;
                if self.relief.add {
                    for (h, s) in heights.iter_mut().zip(terrain.sculpt()) {
                        *h += s;
                    }
                }
                let dirty = terrain.replace_sculpt(heights, clear);
                self.changed(dirty);
                self.elements.after_undo(self.project.terrain.layer());
                self.status = "Relief créé. Ctrl+Z pour revenir en arrière.".into();
            }
            Outcome::Eroded(Some(eroded)) => {
                let dirty = self.project.terrain.edit_all(|f| eroded.apply(f));
                self.changed(dirty);
                self.status = "Érosion terminée. Ctrl+Z pour revenir en arrière.".into();
            }
            Outcome::Read(Ok(import)) => self.relief.import = Some(import),
            Outcome::Read(Err(e)) => self.error = Some(format!("Import impossible : {e}.")),
            Outcome::Imported(heights) => {
                let dirty = self.project.terrain.replace_sculpt(heights, clear);
                self.changed(dirty);
                self.elements.after_undo(self.project.terrain.layer());
                self.status = "Image importée. Ctrl+Z pour revenir en arrière.".into();
            }
        }
    }

    pub(super) fn job_dialog(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.relief.job else { return };
        egui::Modal::new(egui::Id::unique("calcul")).show(ctx, |ui| {
            ui.set_width(280.0);
            ui.heading(job.title);
            ui.add_space(6.0);
            let done = job.progress.done.load(Ordering::Relaxed) as f32 / 1000.0;
            ui.add(egui::ProgressBar::new(done).animate(true).show_percentage());
            ui.add_space(6.0);
            let stopping = job.progress.cancelled.load(Ordering::Relaxed);
            if ui
                .add_enabled(!stopping, egui::Button::new("Arrêter"))
                .clicked()
            {
                job.progress.cancelled.store(true, Ordering::Relaxed);
            }
        });
        ctx.request_repaint();
    }

    pub(super) fn import_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut import) = self.relief.import.take() else {
            return;
        };
        let texture = import.texture.get_or_insert_with(|| {
            let image = import.preview.clone();
            ctx.load_texture("import", image, egui::TextureOptions::LINEAR)
        });
        let texture = egui::load::SizedTexture::from_handle(texture);
        let field = self.project.terrain.field();
        let (width, depth) = (field.width_mm(), field.depth_mm());
        let mut accept = false;
        let modal = egui::Modal::new(egui::Id::unique("import")).show(ctx, |ui| {
            ui.set_max_width(400.0);
            ui.heading("Importer une image");
            ui.label(
                RichText::new(format!(
                    "{} : {} × {} pixels, {} bits",
                    import.name,
                    import.picture.grid.width,
                    import.picture.grid.height,
                    import.picture.bits
                ))
                .weak(),
            );
            ui.add(egui::Image::new(texture).max_size(egui::vec2(260.0, 200.0)));
            let p = &mut import.placement;
            egui::Grid::new("import").num_columns(2).show(ui, |ui| {
                let height = |ui: &mut egui::Ui, name: &str, value: &mut f32| {
                    ui.label(name);
                    ui.add(
                        egui::DragValue::new(value)
                            .custom_parser(parse_number)
                            .range(-300.0..=300.0)
                            .speed(0.1)
                            .fixed_decimals(1)
                            .suffix(" mm"),
                    );
                    ui.end_row();
                };
                height(ui, "Hauteur du blanc", &mut p.white_mm);
                height(ui, "Hauteur du noir", &mut p.black_mm);
                ui.label("Lissage");
                ui.add(
                    egui::Slider::new(&mut p.smooth, 0.0..=10.0)
                        .custom_parser(parse_number)
                        .fixed_decimals(1)
                        .suffix(" px"),
                )
                .on_hover_text("Efface les marches d'une image 8 bits");
                ui.end_row();
            });
            ui.radio_value(&mut p.stretch, false, "Remplir le terrain, sans déformer");
            ui.radio_value(&mut p.stretch, true, "Montrer toute l'image, étirée");
            ui.label(
                RichText::new(format!(
                    "Le relief actuel sera remplacé sur {} × {} mm.",
                    number(width, 0),
                    number(depth, 0)
                ))
                .weak(),
            );
            self.clear_checkbox(ui);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Importer").clicked() {
                    accept = true;
                }
                if ui.button("Annuler").clicked() {
                    ui.close();
                }
            });
        });
        if accept {
            let (picture, placement) = (import.picture, import.placement);
            let field = self.project.terrain.field();
            let size = (field.cols(), field.rows());
            self.start_job(ctx, "Import de l'image", move |_| {
                Outcome::Imported(placement.heights(picture, size))
            });
        } else if !modal.should_close() {
            self.relief.import = Some(import);
        }
    }
}

/// Aperçu réduit de l'image.
fn preview(picture: &Picture) -> egui::ColorImage {
    let grid = &picture.grid;
    let ratio = (400.0 / grid.width.max(grid.height) as f32).min(1.0);
    let size = |n: usize| ((n as f32 * ratio) as usize).max(2);
    let small = grid.resampled(size(grid.width), size(grid.height));
    let bytes: Vec<u8> = small
        .data
        .iter()
        .map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8)
        .collect();
    egui::ColorImage::from_gray([small.width, small.height], &bytes)
}
