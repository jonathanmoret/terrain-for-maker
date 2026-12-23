//! La fenêtre : menus, réglages, vue 3D et gestes de la souris.

use crate::brush::{Brush, Falloff, Stroke, Tip, Tool};
use crate::camera::Camera;
use crate::heightfield::{
    MAX_SIDE_MM, MAX_SPACING_MM, MIN_SIDE_MM, MIN_SPACING_MM, Rect, samples_for,
};
use crate::history::History;
use crate::limits::{Limits, MIN_GAP_MM};
use crate::project::{self, Project, ProjectError};
use crate::render::{Cursor, Scene, TerrainRenderer};
use crate::stl;
use eframe::egui::{self, Color32, Key, KeyboardShortcut, Modifiers, RichText};
use eframe::{egui_wgpu, wgpu};
use glam::{Vec2, Vec3};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

const NEW: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::N);
const OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const SAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
const SAVE_AS: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::S);
const EXPORT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::E);
const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
const REDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);
const REDO_ALT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);

const TOOLS: [(Tool, &str, Key, &str); 4] = [
    (Tool::Raise, "Élever", Key::E, "Ajoute de la matière"),
    (Tool::Lower, "Abaisser", Key::B, "Retire de la matière"),
    (Tool::Smooth, "Lisser", Key::L, "Adoucit le relief"),
    (
        Tool::Flatten,
        "Aplanir",
        Key::A,
        "Ramène à la hauteur du premier clic",
    ),
];

/// Hauteur extrême réglable, au-dessus comme au-dessous du sol de départ.
const LIMIT_RANGE_MM: f32 = 300.0;
const WARNING: Color32 = Color32::from_rgb(240, 180, 60);

/// Action qui ferait perdre le travail non enregistré.
#[derive(Clone, Debug, PartialEq)]
enum Pending {
    New,
    Open,
    Quit,
}

enum Message {
    OpenFile(PathBuf),
    SaveTo(PathBuf, Option<Pending>),
    ExportTo(PathBuf),
    Exported(Result<PathBuf, String>),
}

struct NewTerrain {
    width_mm: f32,
    depth_mm: f32,
    spacing: f32,
}

impl Default for NewTerrain {
    fn default() -> Self {
        Self {
            width_mm: 200.0,
            depth_mm: 200.0,
            spacing: 0.2,
        }
    }
}

pub struct EditorApp {
    render: egui_wgpu::RenderState,
    project: Project,
    history: History,
    path: Option<PathBuf>,
    modified: bool,
    /// Le nouveau terrain doit être envoyé en entier à la carte graphique.
    reload: bool,

    camera: Camera,
    tool: Tool,
    brush: Brush,
    /// Dernières limites réglées, reprises si on les réactive.
    last_limits: Limits,
    stroke: Option<Stroke>,
    /// Heure de la dernière avance du pinceau, en secondes.
    stroke_time: f64,
    hover: Option<Vec3>,
    height_colors: bool,
    show_grid: bool,

    new_dialog: Option<NewTerrain>,
    export_step: Option<usize>,
    confirm: Option<Pending>,
    show_help: bool,
    error: Option<String>,
    status: String,
    quitting: bool,
    exporting: Option<Arc<AtomicU32>>,
    tx: Sender<Message>,
    rx: Receiver<Message>,
}

impl EditorApp {
    pub fn new(cc: &eframe::CreationContext<'_>, file: Option<PathBuf>) -> Result<Self, String> {
        let render = cc
            .wgpu_render_state
            .clone()
            .ok_or("aucune carte graphique compatible n'a été trouvée")?;
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        cc.egui_ctx.global_style_mut(|style| {
            style.number_formatter = egui::style::NumberFormatter::new(|value, decimals| {
                egui::emath::format_with_decimals_in_range(value, decimals).replace('.', ",")
            });
        });
        let renderer = TerrainRenderer::new(&render.device, render.target_format, 4);
        render.renderer.write().callback_resources.insert(renderer);

        let (tx, rx) = channel();
        let size = NewTerrain::default();
        let mut app = Self {
            render,
            project: Project::new(size.width_mm, size.depth_mm, size.spacing),
            history: History::default(),
            path: None,
            modified: false,
            reload: true,
            camera: Camera::framing(size.width_mm, size.depth_mm),
            tool: Tool::Raise,
            brush: Brush::default(),
            last_limits: Limits::default(),
            stroke: None,
            stroke_time: 0.0,
            hover: None,
            height_colors: true,
            show_grid: true,
            new_dialog: None,
            export_step: None,
            confirm: None,
            show_help: false,
            error: None,
            status: "Cliquez sur le terrain pour l'élever.".into(),
            quitting: false,
            exporting: None,
            tx,
            rx,
        };
        if let Some(path) = file {
            app.open(&path);
        }
        Ok(app)
    }

    // --- Projet ---------------------------------------------------------

    fn replace_project(&mut self, project: Project, path: Option<PathBuf>) {
        self.camera = Camera::framing(project.field.width_mm(), project.field.depth_mm());
        self.project = project;
        self.path = path;
        self.last_limits = self.project.limits.unwrap_or_default();
        self.history = History::default();
        self.stroke = None;
        self.hover = None;
        self.modified = false;
        self.reload = true;
    }

    fn open(&mut self, path: &Path) {
        match Project::load(path) {
            Ok(project) => {
                self.replace_project(project, Some(path.to_owned()));
                self.status = format!("Projet ouvert : {}", path.display());
            }
            Err(e) => self.error = Some(format!("Ouverture impossible : {e}.")),
        }
    }

    /// Enregistre, puis poursuit l'action en attente si tout s'est bien passé.
    fn save_to(&mut self, ctx: &egui::Context, path: PathBuf, then: Option<Pending>) {
        self.end_stroke();
        let result: Result<(), ProjectError> = self.project.save(&path);
        match result {
            Ok(()) => {
                self.status = format!("Projet enregistré : {}", path.display());
                self.path = Some(path);
                self.modified = false;
                if let Some(action) = then {
                    self.proceed(ctx, action);
                }
            }
            Err(e) => self.error = Some(format!("Enregistrement impossible : {e}.")),
        }
    }

    fn save(&mut self, ctx: &egui::Context, choose: bool, then: Option<Pending>) {
        match &self.path {
            Some(path) if !choose => self.save_to(ctx, path.clone(), then),
            _ => {
                let name = format!("{}.{}", self.file_stem(), project::EXTENSION);
                let dialog = project_dialog("Enregistrer le projet").set_file_name(name);
                self.ask(ctx, dialog.save_file(), move |mut path| {
                    if path.extension().is_none() {
                        path.set_extension(project::EXTENSION);
                    }
                    Message::SaveTo(path, then)
                });
            }
        }
    }

    fn request(&mut self, ctx: &egui::Context, action: Pending) {
        if self.modified {
            self.confirm = Some(action);
        } else {
            self.proceed(ctx, action);
        }
    }

    fn proceed(&mut self, ctx: &egui::Context, action: Pending) {
        // La suite peut être une autre boîte de dialogue, à dessiner aussitôt.
        ctx.request_repaint();
        match action {
            Pending::New => self.new_dialog = Some(NewTerrain::default()),
            Pending::Open => {
                let dialog = project_dialog("Ouvrir un projet");
                self.ask(ctx, dialog.pick_file(), Message::OpenFile);
            }
            Pending::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Attend la réponse d'un sélecteur de fichiers sans figer la fenêtre.
    fn ask(
        &self,
        ctx: &egui::Context,
        dialog: impl Future<Output = Option<rfd::FileHandle>> + Send + 'static,
        message: impl FnOnce(PathBuf) -> Message + Send + 'static,
    ) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Some(file) = pollster::block_on(dialog) {
                let _ = tx.send(message(file.path().to_owned()));
                ctx.request_repaint();
            }
        });
    }

    fn export_to(&mut self, ctx: &egui::Context, path: PathBuf) {
        let Some(step) = self.export_step.take() else {
            return;
        };
        self.end_stroke();
        let progress = Arc::new(AtomicU32::new(0));
        self.exporting = Some(progress.clone());
        let field = self.project.field.clone();
        let base = self.project.base_mm;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = project::replace_file(&path, |file| {
                let mut out = BufWriter::with_capacity(1 << 20, file);
                stl::write(&field, base, step, &mut out, &progress)
            });
            let _ = tx.send(Message::Exported(
                result.map(|()| path).map_err(|e| e.to_string()),
            ));
            ctx.request_repaint();
        });
    }

    fn handle_messages(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::OpenFile(path) => self.open(&path),
                Message::SaveTo(path, then) => self.save_to(ctx, path, then),
                Message::ExportTo(path) => self.export_to(ctx, path),
                Message::Exported(result) => {
                    self.exporting = None;
                    match result {
                        Ok(path) => self.status = format!("STL exporté : {}", path.display()),
                        Err(e) => self.error = Some(format!("Export impossible : {e}.")),
                    }
                }
            }
        }
    }

    fn file_stem(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map_or("Mon terrain".into(), |s| s.to_string_lossy().into_owned())
    }

    // --- Édition --------------------------------------------------------

    fn upload(&self, rect: Rect) {
        let guard = self.render.renderer.read();
        if let Some(r) = guard.callback_resources.get::<TerrainRenderer>() {
            r.update(&self.render.queue, &self.project.field, rect);
        }
    }

    fn end_stroke(&mut self) {
        if self.stroke.take().is_some() && self.history.commit() {
            self.modified = true;
        }
    }

    fn undo(&mut self) {
        self.end_stroke();
        if let Some(rect) = self.history.undo(&mut self.project.field) {
            self.upload(rect);
            self.modified = true;
        }
    }

    fn redo(&mut self) {
        self.end_stroke();
        if let Some(rect) = self.history.redo(&mut self.project.field) {
            self.upload(rect);
            self.modified = true;
        }
    }

    fn modal_open(&self) -> bool {
        self.new_dialog.is_some()
            || self.export_step.is_some()
            || self.confirm.is_some()
            || self.error.is_some()
            || self.show_help
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.modal_open() || ctx.text_edit_focused() {
            return;
        }
        // Les raccourcis avec Maj d'abord : ils contiennent les autres.
        let pressed = |s: &KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(s));
        if pressed(&SAVE_AS) {
            self.save(ctx, true, None);
        } else if pressed(&SAVE) {
            self.save(ctx, false, None);
        } else if pressed(&REDO_ALT) || pressed(&REDO) {
            self.redo();
        } else if pressed(&UNDO) {
            self.undo();
        } else if pressed(&NEW) {
            self.request(ctx, Pending::New);
        } else if pressed(&OPEN) {
            self.request(ctx, Pending::Open);
        } else if pressed(&EXPORT) {
            self.start_export();
        }
        for (tool, _, key, _) in TOOLS {
            if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(key)) {
                self.tool = tool;
            }
        }
    }

    fn start_export(&mut self) {
        if self.exporting.is_none() {
            // Maille proposée : la plus fine qui garde un fichier raisonnable.
            let field = &self.project.field;
            let step = (1..).find(|&s| stl::triangle_count(field, s) <= 4_000_000);
            self.export_step = step;
        }
    }

    // --- Interface ------------------------------------------------------

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let item =
            |ui: &mut egui::Ui, label: &str, shortcut: Option<&KeyboardShortcut>, on: bool| {
                let mut button = egui::Button::new(label);
                if let Some(s) = shortcut {
                    button = button.shortcut_text(ctx.format_shortcut(s));
                }
                let clicked = ui.add_enabled(on, button).clicked();
                if clicked {
                    ui.close();
                }
                clicked
            };
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("Fichier", |ui| {
                if item(ui, "Nouveau terrain…", Some(&NEW), true) {
                    self.request(&ctx, Pending::New);
                }
                if item(ui, "Ouvrir…", Some(&OPEN), true) {
                    self.request(&ctx, Pending::Open);
                }
                ui.separator();
                if item(ui, "Enregistrer", Some(&SAVE), true) {
                    self.save(&ctx, false, None);
                }
                if item(ui, "Enregistrer sous…", Some(&SAVE_AS), true) {
                    self.save(&ctx, true, None);
                }
                ui.separator();
                if item(
                    ui,
                    "Exporter en STL…",
                    Some(&EXPORT),
                    self.exporting.is_none(),
                ) {
                    self.start_export();
                }
                ui.separator();
                if item(ui, "Quitter", None, true) {
                    self.request(&ctx, Pending::Quit);
                }
            });
            ui.menu_button("Édition", |ui| {
                if item(ui, "Annuler", Some(&UNDO), self.history.can_undo()) {
                    self.undo();
                }
                if item(ui, "Rétablir", Some(&REDO), self.history.can_redo()) {
                    self.redo();
                }
            });
            ui.menu_button("Affichage", |ui| {
                if item(ui, "Recadrer la vue", None, true) {
                    let f = &self.project.field;
                    self.camera = Camera::framing(f.width_mm(), f.depth_mm());
                }
                ui.checkbox(&mut self.height_colors, "Couleurs selon la hauteur");
                ui.checkbox(&mut self.show_grid, "Grille de 1 cm");
            });
            ui.menu_button("Aide", |ui| {
                if item(ui, "Souris et raccourcis…", None, true) {
                    self.show_help = true;
                }
            });
        });
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().slider_width = 130.0;
        ui.add_space(6.0);
        ui.strong("Pinceau");
        for (tool, name, key, hint) in TOOLS {
            let label = format!("{name}  ({})", key.name());
            let button = egui::Button::selectable(self.tool == tool, label)
                .min_size(egui::vec2(ui.available_width(), 26.0));
            if ui.add(button).on_hover_text(hint).clicked() {
                self.tool = tool;
            }
        }
        ui.add_space(8.0);
        ui.label("Rayon");
        ui.add(
            egui::Slider::new(&mut self.brush.radius_mm, 0.5..=250.0)
                .custom_parser(parse_number)
                .logarithmic(true)
                .fixed_decimals(1)
                .suffix(" mm"),
        )
        .on_hover_text("Ctrl + molette");
        if matches!(self.tool, Tool::Raise | Tool::Lower) {
            ui.label("Vitesse");
            ui.add(
                egui::Slider::new(&mut self.brush.speed, 0.5..=100.0)
                    .custom_parser(parse_number)
                    .logarithmic(true)
                    .fixed_decimals(1)
                    .suffix(" mm/s"),
            );
        } else {
            ui.label("Force");
            let mut percent = self.brush.force * 100.0;
            ui.add(
                egui::Slider::new(&mut percent, 1.0..=100.0)
                    .custom_parser(parse_number)
                    .fixed_decimals(0)
                    .suffix(" %"),
            );
            self.brush.force = percent / 100.0;
        }
        ui.add_space(4.0);
        ui.label("Bord");
        ui.horizontal_wrapped(|ui| {
            for (value, name) in [
                (Falloff::Soft, "Doux"),
                (Falloff::Linear, "Droit"),
                (Falloff::Dome, "Dôme"),
                (Falloff::Hard, "Net"),
            ] {
                ui.selectable_value(&mut self.brush.falloff, value, name);
            }
        });
        ui.label("Forme");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.brush.tip, Tip::Round, "Ronde");
            ui.selectable_value(&mut self.brush.tip, Tip::Square, "Carrée");
        });

        ui.add_space(8.0);
        ui.separator();
        ui.strong("Terrain");
        let field = &self.project.field;
        let (lo, hi) = field.min_max();
        egui::Grid::new("terrain").num_columns(2).show(ui, |ui| {
            let mut row = |name: &str, value: String| {
                ui.label(name);
                ui.label(value);
                ui.end_row();
            };
            row(
                "Dimensions",
                format!(
                    "{} × {} mm",
                    number(field.width_mm(), 1),
                    number(field.depth_mm(), 1)
                ),
            );
            row("Finesse", format!("{} mm", number(field.spacing(), 2)));
            row("Point bas", format!("{} mm", number(lo, 1)));
            row("Point haut", format!("{} mm", number(hi, 1)));
            row("Dénivelé", format!("{} mm", number(hi - lo, 1)));
        });
        ui.add_space(4.0);
        self.limits_panel(ui);
        ui.add_space(4.0);
        ui.label("Épaisseur sous le point bas");
        let base = egui::Slider::new(&mut self.project.base_mm, 0.4..=50.0)
            .custom_parser(parse_number)
            .logarithmic(true)
            .fixed_decimals(1)
            .suffix(" mm");
        if ui.add(base).changed() {
            self.modified = true;
        }
        ui.add_space(8.0);
        if ui
            .add_enabled(
                self.exporting.is_none(),
                egui::Button::new("Exporter en STL…"),
            )
            .clicked()
        {
            self.start_export();
        }
    }

    fn limits_panel(&mut self, ui: &mut egui::Ui) {
        let mut on = self.project.limits.is_some();
        if ui
            .checkbox(&mut on, "Limiter la hauteur")
            .on_hover_text("Les pinceaux ne dépassent pas ces hauteurs")
            .changed()
        {
            self.project.limits = on.then_some(self.last_limits);
            self.modified = true;
        }
        let Some(limits) = &mut self.project.limits else {
            return;
        };
        let before = *limits;
        egui::Grid::new("limites").num_columns(2).show(ui, |ui| {
            let height = |ui: &mut egui::Ui, value: &mut f32, range| {
                ui.add(
                    egui::DragValue::new(value)
                        .custom_parser(parse_number)
                        .range(range)
                        .speed(0.1)
                        .fixed_decimals(1)
                        .suffix(" mm"),
                );
                ui.end_row();
            };
            ui.label("Maximum");
            let floor = limits.min_mm + MIN_GAP_MM;
            height(ui, &mut limits.max_mm, floor..=LIMIT_RANGE_MM);
            ui.label("Minimum");
            let ceiling = limits.max_mm - MIN_GAP_MM;
            height(ui, &mut limits.min_mm, -LIMIT_RANGE_MM..=ceiling);
        });
        let limits = *limits;
        self.last_limits = limits;
        self.modified |= limits != before;
        ui.label(RichText::new("0 mm = sol de départ").weak());
        let (lo, hi) = self.project.field.min_max();
        if !limits.contains((lo, hi)) {
            ui.colored_label(WARNING, "Le relief actuel dépasse ces limites.");
        }
        let stretch = ui
            .add_enabled(
                hi - lo >= 1e-4,
                egui::Button::new("Étirer le relief entre les deux"),
            )
            .on_hover_text(
                "Le point bas arrive au minimum, le point haut au maximum. S'annule avec Ctrl+Z.",
            )
            .on_disabled_hover_text("Le terrain est plat : il n'y a rien à étirer.");
        if stretch.clicked() {
            self.end_stroke();
            if let Some(rect) = limits.stretch(&mut self.project.field, &mut self.history) {
                self.upload(rect);
                self.modified = true;
            }
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(progress) = &self.exporting {
                let value = progress.load(Ordering::Relaxed) as f32 / 1000.0;
                ui.label("Export STL");
                ui.add(
                    egui::ProgressBar::new(value)
                        .desired_width(160.0)
                        .show_percentage(),
                );
                ui.ctx().request_repaint();
            } else {
                ui.label(&self.status);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(p) = self.hover {
                    ui.monospace(format!(
                        "X {:>6}  Y {:>6}  hauteur {:>7} mm",
                        number(p.x, 1),
                        number(p.y, 1),
                        number(p.z, 2)
                    ));
                }
            });
        });
    }

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let (rect, response) =
            ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        if rect.width() < 1.0 || rect.height() < 1.0 {
            return;
        }
        let aspect = rect.width() / rect.height();
        let (modifiers, now) = ui.input(|i| (i.modifiers, i.time));

        let delta = response.drag_delta();
        let delta = Vec2::new(delta.x, delta.y);
        if response.dragged_by(egui::PointerButton::Secondary) {
            self.camera.orbit(delta);
        } else if response.dragged_by(egui::PointerButton::Middle) {
            self.camera.pan(delta, rect.height());
        }

        // Position visée sur le terrain.
        self.hover = response.hover_pos().and_then(|p| {
            let ndc = Vec2::new(
                (p.x - rect.left()) / rect.width() * 2.0 - 1.0,
                1.0 - (p.y - rect.top()) / rect.height() * 2.0,
            );
            let (origin, dir) = self.camera.ray(ndc, aspect);
            self.project.field.raycast(origin, dir)
        });

        if response.hovered() {
            // Avec Ctrl, egui transforme la molette en zoom.
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
            if pinch != 1.0 {
                self.brush.radius_mm = (self.brush.radius_mm * pinch).clamp(0.5, 250.0);
            } else if scroll != 0.0 {
                self.camera.zoom((-scroll * 0.003).exp(), self.hover);
            }
        }

        // Maj lisse, Ctrl inverse élever et abaisser.
        let tool = match self.tool {
            _ if modifiers.shift => Tool::Smooth,
            Tool::Raise if modifiers.command => Tool::Lower,
            Tool::Lower if modifiers.command => Tool::Raise,
            t => t,
        };
        let primary = response.is_pointer_button_down_on()
            && ui.input(|i| i.pointer.primary_down())
            && !ui.input(|i| i.pointer.secondary_down() || i.pointer.middle_down());
        if primary {
            if let Some(p) = self.hover {
                let at = p.truncate();
                // Temps réel écoulé : le geste garde la même vitesse sur une
                // machine lente. Une longue pause de l'application est ignorée.
                let dt = match self.stroke {
                    Some(_) => (now - self.stroke_time).clamp(0.0, 0.25) as f32,
                    None => 1.0 / 60.0,
                };
                self.stroke_time = now;
                let field = &mut self.project.field;
                let stroke = self
                    .stroke
                    .get_or_insert_with(|| Stroke::begin(field, &mut self.history, at));
                let brush = Brush {
                    limits: self.project.limits,
                    ..self.brush
                };
                let dirty = stroke.advance(field, &mut self.history, &brush, tool, at, dt);
                if let Some(rect) = dirty {
                    self.upload(rect);
                }
            }
            // L'effet continue tant que le bouton reste enfoncé.
            ui.ctx().request_repaint();
        } else {
            self.end_stroke();
        }

        let color = match tool {
            Tool::Raise => Vec3::new(1.0, 0.45, 0.05),
            Tool::Lower => Vec3::new(0.10, 0.35, 1.0),
            Tool::Smooth => Vec3::new(0.10, 0.80, 0.55),
            Tool::Flatten => Vec3::new(0.80, 0.75, 0.10),
        };
        let scale = ui.pixels_per_point();
        let scene = Scene {
            camera: self.camera,
            viewport_px: Vec2::new(rect.width(), rect.height()) * scale,
            base_mm: self.project.base_mm,
            min_max: self.project.field.min_max(),
            cursor: self.hover.map(|p| Cursor {
                center_mm: p.truncate(),
                radius_mm: self.brush.radius_mm,
                square: self.brush.tip == Tip::Square,
                color,
            }),
            height_colors: self.height_colors,
            grid_mm: self.show_grid.then_some(10.0),
        };
        ui.painter()
            .rect_filled(rect, 0.0, Color32::from_rgb(44, 47, 52));
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            rect,
            Paint { scene },
        ));
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        self.new_terrain_dialog(ctx);
        self.export_dialog(ctx);

        if let Some(action) = self.confirm.clone() {
            let modal = egui::Modal::new(egui::Id::unique("confirmer")).show(ctx, |ui| {
                ui.set_max_width(380.0);
                ui.heading("Enregistrer les modifications ?");
                ui.label("Sinon, le travail depuis le dernier enregistrement sera perdu.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Enregistrer").clicked() {
                        self.confirm = None;
                        self.save(ctx, false, Some(action.clone()));
                    }
                    if ui.button("Ne pas enregistrer").clicked() {
                        self.confirm = None;
                        self.proceed(ctx, action);
                    }
                    if ui.button("Annuler").clicked() {
                        self.confirm = None;
                    }
                });
            });
            if modal.should_close() {
                self.confirm = None;
            }
        }

        if self.show_help {
            let modal = egui::Modal::new(egui::Id::unique("aide")).show(ctx, |ui| {
                ui.heading("Souris et raccourcis");
                egui::Grid::new("raccourcis")
                    .num_columns(2)
                    .striped(true)
                    .show(ui, |ui| {
                        for (key, effect) in [
                            ("Clic gauche", "Utiliser le pinceau"),
                            ("Clic droit + glisser", "Tourner autour du terrain"),
                            ("Clic molette + glisser", "Déplacer la vue"),
                            ("Molette", "Zoomer vers la souris"),
                            ("Ctrl + molette", "Changer le rayon du pinceau"),
                            ("Maj + clic", "Lisser, quel que soit l'outil"),
                            ("Ctrl + clic", "Inverser élever et abaisser"),
                            ("E, B, L, A", "Élever, abaisser, lisser, aplanir"),
                        ] {
                            ui.strong(key);
                            ui.label(effect);
                            ui.end_row();
                        }
                    });
                ui.label("Sur Mac, la touche Commande remplace Ctrl.");
                ui.add_space(8.0);
                if ui.button("Fermer").clicked() {
                    ui.close();
                }
            });
            if modal.should_close() {
                self.show_help = false;
            }
        }

        if let Some(error) = &self.error {
            let modal = egui::Modal::new(egui::Id::unique("erreur")).show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.heading("Un problème est survenu");
                ui.label(error);
                ui.add_space(8.0);
                if ui.button("Fermer").clicked() {
                    ui.close();
                }
            });
            if modal.should_close() {
                self.error = None;
            }
        }
    }

    fn new_terrain_dialog(&mut self, ctx: &egui::Context) {
        let Some(size) = &mut self.new_dialog else {
            return;
        };
        let mut create = false;
        let modal = egui::Modal::new(egui::Id::unique("nouveau")).show(ctx, |ui| {
            ui.heading("Nouveau terrain");
            ui.add_space(4.0);
            egui::Grid::new("dimensions").num_columns(2).show(ui, |ui| {
                let side = |ui: &mut egui::Ui, value: &mut f32| {
                    ui.add(
                        egui::DragValue::new(value)
                            .custom_parser(parse_number)
                            .range(MIN_SIDE_MM..=MAX_SIDE_MM)
                            .max_decimals(1)
                            .suffix(" mm"),
                    );
                };
                ui.label("Largeur");
                side(ui, &mut size.width_mm);
                ui.end_row();
                ui.label("Profondeur");
                side(ui, &mut size.depth_mm);
                ui.end_row();
                ui.label("Finesse");
                ui.horizontal(|ui| {
                    for (value, name) in [(0.1, "0,1 mm"), (0.2, "0,2 mm"), (0.5, "0,5 mm")] {
                        ui.selectable_value(&mut size.spacing, value, name);
                    }
                    ui.add(
                        egui::DragValue::new(&mut size.spacing)
                            .custom_parser(parse_number)
                            .range(MIN_SPACING_MM..=MAX_SPACING_MM)
                            .speed(0.01)
                            .max_decimals(2)
                            .suffix(" mm"),
                    );
                });
                ui.end_row();
            });
            let points =
                samples_for(size.width_mm, size.spacing) * samples_for(size.depth_mm, size.spacing);
            ui.label(
                RichText::new(format!(
                    "{} millions de points",
                    number(points as f32 / 1e6, 1)
                ))
                .weak(),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Créer").clicked() {
                    create = true;
                    ui.close();
                }
                if ui.button("Annuler").clicked() {
                    ui.close();
                }
            });
        });
        let close = modal.should_close();
        if create {
            let project = Project::new(size.width_mm, size.depth_mm, size.spacing);
            self.replace_project(project, None);
            self.status = "Nouveau terrain.".into();
        }
        if close {
            self.new_dialog = None;
        }
    }

    fn export_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut step) = self.export_step else {
            return;
        };
        let mut choose = false;
        let field = &self.project.field;
        let base_mm = &mut self.project.base_mm;
        let mut base_changed = false;
        let modal = egui::Modal::new(egui::Id::unique("export")).show(ctx, |ui| {
            ui.heading("Exporter en STL");
            ui.add_space(4.0);
            egui::Grid::new("export").num_columns(2).show(ui, |ui| {
                ui.label("Finesse du maillage");
                let label = |s: usize| format!("{} mm", number(s as f32 * field.spacing(), 2));
                egui::ComboBox::from_id_salt("maille")
                    .selected_text(label(step))
                    .show_ui(ui, |ui| {
                        for s in 1..=10 {
                            ui.selectable_value(&mut step, s, label(s));
                        }
                    });
                ui.end_row();
                ui.label("Épaisseur sous le point bas");
                base_changed = ui
                    .add(
                        egui::DragValue::new(base_mm)
                            .custom_parser(parse_number)
                            .range(0.4..=50.0)
                            .speed(0.1)
                            .suffix(" mm"),
                    )
                    .changed();
                ui.end_row();
                let (lo, hi) = field.min_max();
                ui.label("Pièce");
                ui.label(format!(
                    "{} × {} × {} mm",
                    number(field.width_mm(), 1),
                    number(field.depth_mm(), 1),
                    number(hi - lo + *base_mm, 1)
                ));
                ui.end_row();
                let triangles = stl::triangle_count(field, step);
                ui.label("Fichier");
                ui.label(format!(
                    "{} millions de triangles, {} Mo",
                    number(triangles as f32 / 1e6, 1),
                    number(stl::file_size(triangles) as f32 / 1e6, 0)
                ));
                ui.end_row();
            });
            if stl::triangle_count(field, step) > 10_000_000 {
                ui.colored_label(
                    WARNING,
                    "Ce fichier risque d'être trop lourd pour votre logiciel d'impression.",
                );
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Exporter…").clicked() {
                    choose = true;
                }
                if ui.button("Annuler").clicked() {
                    ui.close();
                }
            });
        });
        self.export_step = (!modal.should_close()).then_some(step);
        self.modified |= base_changed;
        if choose {
            let dialog = rfd::AsyncFileDialog::new()
                .set_title("Exporter en STL")
                .add_filter("Fichier STL", &["stl"])
                .set_file_name(format!("{}.stl", self.file_stem()));
            self.ask(ctx, dialog.save_file(), |mut path| {
                if path.extension().is_none() {
                    path.set_extension("stl");
                }
                Message::ExportTo(path)
            });
        }
    }
}

/// Lit un nombre écrit avec une virgule ou un point.
fn parse_number(text: &str) -> Option<f64> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    text.replace(',', ".").parse().ok()
}

/// Écrit un nombre avec une virgule.
fn number(value: f32, decimals: usize) -> String {
    format!("{value:.decimals$}").replace('.', ",")
}

fn project_dialog(title: &str) -> rfd::AsyncFileDialog {
    rfd::AsyncFileDialog::new()
        .set_title(title)
        .add_filter("Projet de terrain", &[project::EXTENSION])
}

impl eframe::App for EditorApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_messages(&ctx);
        self.shortcuts(&ctx);

        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.modified {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm = Some(Pending::Quit);
        }
        let mark = if self.modified { "*" } else { "" };
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "{}{mark} - Terrain for Maker",
            self.file_stem()
        )));

        egui::Panel::top("menus").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("etat").show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("outils")
            .resizable(false)
            .exact_size(230.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.side_panel(ui));
            });
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui));
        self.dialogs(&ctx);

        if std::mem::take(&mut self.reload) {
            let mut guard = self.render.renderer.write();
            if let Some(r) = guard.callback_resources.get_mut::<TerrainRenderer>() {
                r.load(&self.render.device, &self.render.queue, &self.project.field);
            }
        }
    }
}

/// Dessine le terrain au milieu de l'interface.
struct Paint {
    scene: Scene,
}

impl egui_wgpu::CallbackTrait for Paint {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(r) = resources.get_mut::<TerrainRenderer>() {
            r.prepare(device, queue, &self.scene);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(r) = resources.get::<TerrainRenderer>() {
            r.draw(pass);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_use_a_comma_and_both_separators_are_read() {
        assert_eq!(number(12.34, 1), "12,3");
        assert_eq!(parse_number(" 0,25 "), Some(0.25));
        assert_eq!(parse_number("1 250.5"), Some(1250.5));
        assert_eq!(parse_number("abc"), None);
    }
}
