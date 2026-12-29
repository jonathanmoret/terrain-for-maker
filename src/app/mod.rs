//! La fenêtre : menus, réglages, vue 3D et gestes de la souris.

pub mod capture;
mod elements;
mod export;
mod relief;

use crate::brush::{Brush, Falloff, Stroke, Tip, Tool};
use crate::camera::Camera;
use crate::heightfield::{
    MAX_SIDE_MM, MAX_SPACING_MM, MIN_SIDE_MM, MIN_SPACING_MM, Rect, samples_for,
};
use crate::limits::{Limits, MIN_GAP_MM};
use crate::project::{self, Project, ProjectError};
use crate::render::{Cursor, Palette, Scene, TerrainRenderer};
use crate::terrain::limits_after;
use eframe::egui::{self, Color32, Key, KeyboardShortcut, Modifiers, RichText};
use eframe::{egui_wgpu, wgpu};
use glam::{Vec2, Vec3};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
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

const TOOLS: [(Tool, &str, Key, &str); 7] = [
    (Tool::Raise, "Élever", Key::E, "Ajoute de la matière"),
    (Tool::Lower, "Abaisser", Key::B, "Retire de la matière"),
    (Tool::Smooth, "Lisser", Key::L, "Adoucit le relief"),
    (
        Tool::Flatten,
        "Aplanir",
        Key::A,
        "Ramène à la hauteur du premier clic",
    ),
    (
        Tool::Noise,
        "Bruit",
        Key::N,
        "Ajoute des irrégularités, comme de la roche",
    ),
    (
        Tool::Terrace,
        "Terrasses",
        Key::T,
        "Taille des paliers réguliers",
    ),
    (
        Tool::Ramp,
        "Pente",
        Key::P,
        "Glissez d'un point à un autre pour les relier par une pente droite",
    ),
];

/// Hauteur extrême réglable, au-dessus comme au-dessous du sol de départ.
const LIMIT_RANGE_MM: f32 = 300.0;
const RAMP_STROKE: egui::Stroke = egui::Stroke {
    width: 2.0,
    color: Color32::WHITE,
};
const WARNING: Color32 = Color32::from_rgb(240, 180, 60);

/// Façon de modeler le terrain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Brushes,
    Elements,
    Relief,
}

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
    ExportComputed(export::Computed),
    Exported(Result<PathBuf, String>),
    OpenImage(PathBuf),
    Job(relief::Outcome),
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
    path: Option<PathBuf>,
    modified: bool,
    /// Le nouveau terrain doit être envoyé en entier à la carte graphique.
    reload: bool,

    camera: Camera,
    /// L'autre vue, reprise quand on passe du dessus à la 3D.
    other_camera: Option<Camera>,
    /// Proportions de la vue, largeur sur hauteur.
    aspect: f32,
    mode: Mode,
    elements: elements::Editor,
    relief: relief::Settings,
    tool: Tool,
    brush: Brush,
    /// Dernières limites réglées, reprises si on les réactive.
    last_limits: Limits,
    stroke: Option<Stroke>,
    /// Heure de la dernière avance du pinceau, en secondes.
    stroke_time: f64,
    /// Départ de la pente en cours de tracé.
    ramp_from: Option<Vec2>,
    hover: Option<Vec3>,
    palette: Palette,
    show_grid: bool,

    new_dialog: Option<NewTerrain>,
    /// Nouvelles hauteurs extrêmes, quand leur fenêtre est ouverte.
    remap_dialog: Option<Limits>,
    export: export::Exporter,
    confirm: Option<Pending>,
    show_help: bool,
    error: Option<String>,
    status: String,
    /// Titre actuel de la fenêtre.
    title: String,
    quitting: bool,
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
            path: None,
            modified: false,
            reload: true,
            camera: Camera::framing(size.width_mm, size.depth_mm),
            other_camera: None,
            aspect: 1.5,
            mode: Mode::Brushes,
            elements: Default::default(),
            relief: Default::default(),
            tool: Tool::Raise,
            brush: Brush::default(),
            last_limits: Limits::default(),
            stroke: None,
            stroke_time: 0.0,
            ramp_from: None,
            hover: None,
            palette: Palette::Heights,
            show_grid: true,
            new_dialog: None,
            remap_dialog: None,
            export: Default::default(),
            confirm: None,
            show_help: false,
            error: None,
            status: "Cliquez sur le terrain pour l'élever.".into(),
            title: String::new(),
            quitting: false,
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
        self.project = project;
        self.frame_view();
        self.other_camera = None;
        self.path = path;
        self.last_limits = self.project.terrain.limits().unwrap_or_default();
        self.elements.select(None);
        self.stroke = None;
        self.ramp_from = None;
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

    fn handle_messages(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::OpenFile(path) => self.open(&path),
                Message::SaveTo(path, then) => self.save_to(ctx, path, then),
                Message::ExportTo(path) => self.export_to(ctx, path),
                Message::ExportComputed(computed) => self.export_computed(computed),
                Message::Exported(result) => {
                    self.export.progress = None;
                    match result {
                        Ok(path) => self.status = format!("Export terminé : {}", path.display()),
                        Err(e) => self.error = Some(format!("Export impossible : {e}.")),
                    }
                }
                Message::OpenImage(path) => self.read_image(ctx, path),
                Message::Job(outcome) => self.finish_job(outcome),
            }
        }
    }

    fn file_stem(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map_or("Mon terrain".into(), |s| s.to_string_lossy().into_owned())
    }

    // --- Vue ------------------------------------------------------------

    /// Montre tout le terrain, sans changer de type de vue.
    fn frame_view(&mut self) {
        let field = self.project.terrain.field();
        let (width, depth) = (field.width_mm(), field.depth_mm());
        self.camera = if self.camera.flat {
            Camera::plan(width, depth, self.aspect)
        } else {
            Camera::framing(width, depth)
        };
    }

    /// Passe de la 3D à la vue de dessus, et inversement.
    fn set_flat_view(&mut self, flat: bool) {
        if self.camera.flat == flat {
            return;
        }
        let field = self.project.terrain.field();
        let (width, depth) = (field.width_mm(), field.depth_mm());
        let next = self.other_camera.take().unwrap_or(if flat {
            Camera::plan(width, depth, self.aspect)
        } else {
            Camera::framing(width, depth)
        });
        self.other_camera = Some(std::mem::replace(&mut self.camera, next));
    }

    fn set_mode(&mut self, mode: Mode) {
        if self.mode == mode {
            return;
        }
        self.end_stroke();
        self.elements.stop();
        // Les points se posent sur un plan, le reste se modèle en volume.
        self.set_flat_view(mode == Mode::Elements);
        self.mode = mode;
        self.status.clear();
    }

    // --- Édition --------------------------------------------------------

    /// Montre une zone modifiée et retient que le projet a changé.
    fn changed(&mut self, dirty: Option<Rect>) {
        let Some(rect) = dirty else { return };
        self.modified = true;
        let guard = self.render.renderer.read();
        if let Some(r) = guard.callback_resources.get::<TerrainRenderer>() {
            r.update(&self.render.queue, self.project.terrain.field(), rect);
        }
    }

    /// Termine le geste en cours : il devient une étape annulable.
    fn end_stroke(&mut self) {
        self.stroke = None;
        self.ramp_from = None;
        self.modified |= self.project.terrain.commit();
    }

    fn undo(&mut self) {
        if self.elements.undo_start() {
            return;
        }
        self.end_stroke();
        let dirty = self.project.terrain.undo();
        self.changed(dirty);
        self.elements.after_undo(self.project.terrain.layer());
    }

    fn redo(&mut self) {
        self.end_stroke();
        let dirty = self.project.terrain.redo();
        self.changed(dirty);
        self.elements.after_undo(self.project.terrain.layer());
    }

    fn modal_open(&self) -> bool {
        self.new_dialog.is_some()
            || self.remap_dialog.is_some()
            || self.export.is_open()
            || self.confirm.is_some()
            || self.error.is_some()
            || self.show_help
            || self.relief.busy()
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
            self.start_export(None);
        }
        let key = |key| ctx.input(|i| i.modifiers.is_none() && i.key_pressed(key));
        if key(Key::V) {
            self.set_flat_view(!self.camera.flat);
        }
        match self.mode {
            Mode::Brushes => {
                for (tool, _, shortcut, _) in TOOLS {
                    if key(shortcut) {
                        self.tool = tool;
                    }
                }
            }
            Mode::Elements => {
                if key(Key::Delete) || key(Key::Backspace) {
                    self.remove_selected();
                } else if key(Key::Enter) {
                    self.elements.finish_curve();
                } else if key(Key::Escape) && !self.elements.finish_curve() {
                    self.elements.select(None);
                }
            }
            Mode::Relief => {}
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
                let free = self.export.progress.is_none();
                if item(ui, "Exporter…", Some(&EXPORT), free) {
                    self.start_export(None);
                }
                ui.add_enabled_ui(free, |ui| {
                    ui.menu_button("Exporter en", |ui| {
                        for (kind, name) in export::Kind::ALL {
                            if item(ui, name, None, true) {
                                self.start_export(Some(kind));
                            }
                        }
                    });
                });
                ui.separator();
                if item(ui, "Quitter", None, true) {
                    self.request(&ctx, Pending::Quit);
                }
            });
            ui.menu_button("Édition", |ui| {
                if item(ui, "Annuler", Some(&UNDO), self.project.terrain.can_undo()) {
                    self.undo();
                }
                if item(ui, "Rétablir", Some(&REDO), self.project.terrain.can_redo()) {
                    self.redo();
                }
                ui.separator();
                if item(ui, "Changer les hauteurs…", None, self.can_remap()) {
                    self.open_remap();
                }
            });
            ui.menu_button("Affichage", |ui| {
                if item(ui, "Recadrer la vue", None, true) {
                    self.frame_view();
                }
                let mut flat = self.camera.flat;
                if ui
                    .checkbox(&mut flat, format!("Vue de dessus  ({})", Key::V.name()))
                    .changed()
                {
                    self.set_flat_view(flat);
                }
                ui.checkbox(&mut self.show_grid, "Grille de 1 cm");
                ui.separator();
                for (palette, name) in [
                    (Palette::Heights, "Couleurs selon la hauteur"),
                    (Palette::Gray, "Niveaux de gris"),
                    (Palette::Plain, "Couleur unie"),
                ] {
                    ui.radio_value(&mut self.palette, palette, name);
                }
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
        ui.horizontal(|ui| {
            for (mode, name, hint) in [
                (Mode::Brushes, "Pinceaux", "Modeler à la main"),
                (
                    Mode::Elements,
                    "Points",
                    "Poser des points, des droites, des courbes et des ondes",
                ),
                (
                    Mode::Relief,
                    "Relief",
                    "Générer, éroder ou importer tout le terrain",
                ),
            ] {
                let button = egui::Button::selectable(self.mode == mode, name)
                    .min_size(egui::vec2(0.0, 26.0));
                if ui.add(button).on_hover_text(hint).clicked() {
                    self.set_mode(mode);
                }
            }
        });
        ui.separator();
        match self.mode {
            Mode::Brushes => self.brush_panel(ui),
            Mode::Elements => self.elements_panel(ui),
            Mode::Relief => self.relief_panel(ui),
        }
        ui.add_space(8.0);
        ui.separator();
        self.terrain_panel(ui);
    }

    fn brush_panel(&mut self, ui: &mut egui::Ui) {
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
        if self.tool == Tool::Ramp {
            ui.label(RichText::new("Glissez du départ à l'arrivée.").weak());
        } else if matches!(self.tool, Tool::Raise | Tool::Lower | Tool::Noise) {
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
        if self.tool == Tool::Noise {
            ui.label("Taille des bosses");
            length_slider(ui, &mut self.brush.grain_mm, 0.5..=50.0);
        }
        if self.tool == Tool::Terrace {
            ui.label("Hauteur d'une marche");
            length_slider(ui, &mut self.brush.terrace_mm, 0.2..=50.0);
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
    }

    fn terrain_panel(&mut self, ui: &mut egui::Ui) {
        ui.strong("Terrain");
        let field = self.project.terrain.field();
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
        if ui
            .add_enabled(self.can_remap(), egui::Button::new("Changer les hauteurs…"))
            .on_hover_text("Interpole tout le relief entre deux nouvelles hauteurs")
            .on_disabled_hover_text("Le terrain est plat : il n'y a rien à interpoler.")
            .clicked()
        {
            self.open_remap();
        }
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
                self.export.progress.is_none(),
                egui::Button::new("Exporter…"),
            )
            .clicked()
        {
            self.start_export(None);
        }
    }

    fn limits_panel(&mut self, ui: &mut egui::Ui) {
        let current = self.project.terrain.limits();
        let mut on = current.is_some();
        if ui
            .checkbox(&mut on, "Limiter la hauteur")
            .on_hover_text("Les outils ne dépassent pas ces hauteurs")
            .changed()
        {
            self.set_limits(on.then_some(self.last_limits));
        }
        let Some(mut limits) = self.project.terrain.limits() else {
            return;
        };
        let before = limits;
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
        if limits != before {
            self.last_limits = limits;
            self.set_limits(Some(limits));
        }
        ui.label(RichText::new("0 mm = sol de départ").weak());
        let (lo, hi) = self.project.terrain.field().min_max();
        if !limits.contains((lo, hi)) {
            ui.colored_label(WARNING, "Le relief actuel dépasse ces limites.");
        }
    }

    fn set_limits(&mut self, limits: Option<Limits>) {
        self.end_stroke();
        self.modified = true;
        let dirty = self.project.terrain.set_limits(limits);
        self.changed(dirty);
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(progress) = &self.export.progress {
                let value = progress.load(Ordering::Relaxed) as f32 / 1000.0;
                ui.label("Export");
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
        self.aspect = rect.width() / rect.height();

        let delta = response.drag_delta();
        let delta = Vec2::new(delta.x, delta.y);
        if response.dragged_by(egui::PointerButton::Secondary) && !self.camera.flat {
            self.camera.orbit(delta);
        } else if response.dragged_by(egui::PointerButton::Middle)
            || response.dragged_by(egui::PointerButton::Secondary)
        {
            self.camera.pan(delta, rect.height());
        }

        // Position visée sur le terrain.
        self.hover = response.hover_pos().and_then(|p| {
            let (origin, dir) = self.ray(rect, p);
            self.project.terrain.field().raycast(origin, dir)
        });

        if response.hovered() {
            // Avec Ctrl, egui transforme la molette en zoom.
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
            if pinch != 1.0 {
                match self.mode {
                    Mode::Brushes => {
                        self.brush.radius_mm = (self.brush.radius_mm * pinch).clamp(0.5, 250.0);
                    }
                    Mode::Elements => self.resize_selected(pinch),
                    Mode::Relief => {}
                }
            } else if scroll != 0.0 {
                self.camera.zoom((-scroll * 0.003).exp(), self.hover);
            }
        }

        let primary = response.is_pointer_button_down_on()
            && ui.input(|i| i.pointer.primary_down())
            && !ui.input(|i| i.pointer.secondary_down() || i.pointer.middle_down());
        let cursor = match self.mode {
            Mode::Brushes => self.use_brush(ui, rect, primary),
            Mode::Elements => {
                self.use_elements(ui, rect, &response, primary);
                None
            }
            Mode::Relief => None,
        };
        let scale = ui.pixels_per_point();
        let scene = Scene {
            camera: self.camera,
            viewport_px: Vec2::new(rect.width(), rect.height()) * scale,
            base_mm: self.project.base_mm,
            min_max: self.project.terrain.field().min_max(),
            cursor,
            palette: self.palette,
            grid_mm: self.show_grid.then_some(10.0),
        };
        ui.painter()
            .rect_filled(rect, 0.0, Color32::from_rgb(44, 47, 52));
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            rect,
            Paint { scene },
        ));
        let painter = ui.painter_at(rect);
        match self.mode {
            Mode::Brushes => {
                if let (Some(a), Some(b)) = (self.ramp_from, self.hover) {
                    self.draw_path(&painter, rect, &[a, b.truncate()], RAMP_STROKE);
                }
            }
            Mode::Elements => self.draw_elements(&painter, rect),
            Mode::Relief => {}
        }
    }

    /// Un coup de pinceau, et le contour à dessiner sous la souris.
    fn use_brush(&mut self, ui: &egui::Ui, view: egui::Rect, primary: bool) -> Option<Cursor> {
        let (modifiers, now) = ui.input(|i| (i.modifiers, i.time));
        // Maj lisse, Ctrl inverse élever et abaisser.
        let tool = match self.tool {
            _ if modifiers.shift && self.ramp_from.is_none() => Tool::Smooth,
            Tool::Raise if modifiers.command => Tool::Lower,
            Tool::Lower if modifiers.command => Tool::Raise,
            t => t,
        };
        if primary && tool == Tool::Ramp && self.stroke.is_none() {
            if self.ramp_from.is_none() {
                // La souris a pu avancer depuis le clic.
                let start = ui.input(|i| i.pointer.press_origin());
                self.ramp_from = start
                    .map(|p| self.ray(view, p))
                    .and_then(|(origin, dir)| self.project.terrain.field().raycast(origin, dir))
                    .map(|p| p.truncate());
            }
        } else if primary {
            if let Some(p) = self.hover {
                let at = p.truncate();
                // Temps réel écoulé : le geste garde la même vitesse sur une
                // machine lente. Une longue pause de l'application est ignorée.
                let dt = match self.stroke {
                    Some(_) => (now - self.stroke_time).clamp(0.0, 0.25) as f32,
                    None => 1.0 / 60.0,
                };
                self.stroke_time = now;
                let terrain = &mut self.project.terrain;
                let stroke = self.stroke.get_or_insert_with(|| terrain.begin_stroke(at));
                let dirty = terrain.advance(stroke, &self.brush, tool, at, dt);
                self.changed(dirty);
            }
            // L'effet continue tant que le bouton reste enfoncé.
            ui.ctx().request_repaint();
        } else {
            if let (Some(a), Some(b)) = (self.ramp_from.take(), self.hover) {
                let dirty = self.project.terrain.ramp(&self.brush, a, b.truncate());
                self.changed(dirty);
            }
            if self.stroke.is_some() {
                self.end_stroke();
            }
        }

        let color = match tool {
            Tool::Raise => Vec3::new(1.0, 0.45, 0.05),
            Tool::Lower => Vec3::new(0.10, 0.35, 1.0),
            Tool::Smooth => Vec3::new(0.10, 0.80, 0.55),
            Tool::Flatten => Vec3::new(0.80, 0.75, 0.10),
            Tool::Noise => Vec3::new(0.75, 0.30, 0.90),
            Tool::Terrace => Vec3::new(0.95, 0.60, 0.45),
            Tool::Ramp => Vec3::new(0.90, 0.90, 0.90),
        };
        self.hover.map(|p| Cursor {
            center_mm: p.truncate(),
            radius_mm: self.brush.radius_mm,
            // Le passage d'une pente a toujours des bouts ronds.
            square: self.brush.tip == Tip::Square && tool != Tool::Ramp,
            color,
        })
    }

    /// Rayon qui passe par un point de la fenêtre.
    fn ray(&self, view: egui::Rect, p: egui::Pos2) -> (Vec3, Vec3) {
        let ndc = Vec2::new(
            (p.x - view.left()) / view.width() * 2.0 - 1.0,
            1.0 - (p.y - view.top()) / view.height() * 2.0,
        );
        self.camera.ray(ndc, self.aspect)
    }

    /// Place dans la fenêtre d'un point du plan, posé sur le relief.
    fn on_screen(&self, view: egui::Rect, p: Vec2) -> Option<egui::Pos2> {
        let z = self.project.terrain.field().sample(p.x, p.y);
        let q = self.camera.view_proj(self.aspect) * p.extend(z).extend(1.0);
        (q.w > 1e-3).then(|| {
            egui::pos2(
                view.left() + (q.x / q.w + 1.0) * 0.5 * view.width(),
                view.top() + (1.0 - q.y / q.w) * 0.5 * view.height(),
            )
        })
    }

    /// Ligne qui suit le relief entre des points du plan.
    fn draw_path(
        &self,
        painter: &egui::Painter,
        view: egui::Rect,
        path: &[Vec2],
        stroke: egui::Stroke,
    ) {
        let mut line = Vec::new();
        for pair in path.windows(2) {
            // Vu de dessus, une ligne droite le reste.
            let parts = if self.camera.flat {
                1
            } else {
                (pair[0].distance(pair[1]) / 2.0).clamp(1.0, 200.0) as usize
            };
            for i in 0..=parts {
                match self.on_screen(view, pair[0].lerp(pair[1], i as f32 / parts as f32)) {
                    Some(p) => line.push(p),
                    None => {
                        painter.line(std::mem::take(&mut line), stroke);
                    }
                }
            }
        }
        painter.line(line, stroke);
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        self.new_terrain_dialog(ctx);
        self.remap_heights_dialog(ctx);
        self.export_dialog(ctx);
        self.import_dialog(ctx);
        self.job_dialog(ctx);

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
                            (
                                "Clic droit + glisser",
                                "Tourner, ou déplacer la vue de dessus",
                            ),
                            ("Clic molette + glisser", "Déplacer la vue"),
                            ("Molette", "Zoomer vers la souris"),
                            ("Ctrl + molette", "Changer le rayon ou la longueur d'onde"),
                            ("Maj + clic", "Lisser, quel que soit l'outil"),
                            ("Ctrl + clic", "Inverser élever et abaisser"),
                            ("E, B, L, A", "Élever, abaisser, lisser, aplanir"),
                            ("N, T, P", "Bruit, terrasses, pente"),
                            ("V", "Vue de dessus ou vue 3D"),
                            (
                                "Mode Points : clic",
                                "Poser, choisir ou déplacer un élément",
                            ),
                            (
                                "Mode Points : Maj",
                                "Aligner une droite ou une poignée tous les 15°",
                            ),
                            ("Courbe : glisser", "Arrondir le point posé"),
                            ("Courbe : Entrée", "Terminer le tracé"),
                            ("Courbe : double clic", "Ajouter un point sur la courbe"),
                            ("Courbe : Alt", "Déplacer une poignée sans l'autre"),
                            ("Suppr", "Supprimer l'élément choisi"),
                        ] {
                            ui.strong(key);
                            ui.label(effect);
                            ui.end_row();
                        }
                    });
                ui.label("Sur Mac, la touche Commande remplace Ctrl.");
                ui.weak(concat!("Terrain for Maker ", env!("CARGO_PKG_VERSION")));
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

    fn can_remap(&self) -> bool {
        let (lo, hi) = self.project.terrain.field().min_max();
        hi - lo >= 1e-4
    }

    fn open_remap(&mut self) {
        self.end_stroke();
        // Les limites réglées sont souvent les hauteurs voulues.
        let (min_mm, max_mm) = self.project.terrain.field().min_max();
        let tenth = |v: f32| (v * 10.0).round() / 10.0;
        self.remap_dialog = Some(self.project.terrain.limits().unwrap_or(Limits {
            min_mm: tenth(min_mm),
            max_mm: tenth(max_mm).max(tenth(min_mm) + MIN_GAP_MM),
        }));
    }

    fn remap_heights_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut target) = self.remap_dialog else {
            return;
        };
        let (lo, hi) = self.project.terrain.field().min_max();
        let limits = self.project.terrain.limits();
        let mut apply = false;
        let modal = egui::Modal::new(egui::Id::unique("hauteurs")).show(ctx, |ui| {
            ui.set_max_width(340.0);
            ui.heading("Changer les hauteurs");
            ui.label("Tout le relief est interpolé entre les nouvelles hauteurs.");
            ui.add_space(4.0);
            egui::Grid::new("hauteurs")
                .num_columns(3)
                .spacing([16.0, 6.0])
                .show(ui, |ui| {
                    ui.label("");
                    ui.weak("Actuelle");
                    ui.weak("Nouvelle");
                    ui.end_row();
                    let mut row = |name: &str, now: f32, value: &mut f32, range| {
                        ui.label(name);
                        ui.label(format!("{} mm", number(now, 1)));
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
                    let floor = target.min_mm + MIN_GAP_MM;
                    row("Point haut", hi, &mut target.max_mm, floor..=LIMIT_RANGE_MM);
                    let ceiling = target.max_mm - MIN_GAP_MM;
                    row(
                        "Point bas",
                        lo,
                        &mut target.min_mm,
                        -LIMIT_RANGE_MM..=ceiling,
                    );
                });
            ui.add_space(4.0);
            let scale = (target.max_mm - target.min_mm) / (hi - lo).max(1e-4);
            ui.label(format!("Dénivelé multiplié par {}", number(scale, 2)));
            ui.weak("0 mm = sol de départ");
            let moved = limits.map(|l| limits_after(l, (lo, hi), target));
            if let Some(l) = moved.filter(|_| moved != limits) {
                ui.colored_label(
                    WARNING,
                    format!(
                        "Les limites de hauteur iront de {} à {} mm.",
                        number(l.min_mm, 1),
                        number(l.max_mm, 1)
                    ),
                );
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Appliquer").clicked() {
                    apply = true;
                    ui.close();
                }
                if ui.button("Annuler").clicked() {
                    ui.close();
                }
            });
        });
        self.remap_dialog = (!modal.should_close()).then_some(target);
        if apply {
            let dirty = self.project.terrain.remap(target);
            self.changed(dirty);
            self.last_limits = self.project.terrain.limits().unwrap_or(self.last_limits);
            self.status = "Hauteurs changées. Ctrl+Z pour revenir en arrière.".into();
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
}

/// Réglage d'une longueur, plus précis pour les petites valeurs.
fn length_slider(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) -> egui::Response {
    ui.add(
        egui::Slider::new(value, range)
            .custom_parser(parse_number)
            .logarithmic(true)
            .fixed_decimals(1)
            .suffix(" mm"),
    )
}

/// Réglage d'une part, affichée en pour cent.
fn percent_slider(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) -> egui::Response {
    let mut percent = *value * 100.0;
    let response = ui.add(
        egui::Slider::new(&mut percent, *range.start() * 100.0..=*range.end() * 100.0)
            .custom_parser(parse_number)
            .fixed_decimals(0)
            .suffix(" %"),
    );
    if response.changed() {
        *value = percent / 100.0;
    }
    response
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
        let title = format!("{}{mark} - Terrain for Maker", self.file_stem());
        // Chaque commande redessine la fenêtre : rien à envoyer sans changement.
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        egui::Panel::top("menus").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("etat").show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("outils")
            .resizable(false)
            .exact_size(230.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.side_panel(ui));
            });
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui));
        // Un réglage à la souris ou à la molette forme une seule étape.
        if ctx.input(|i| !i.pointer.any_down() && i.zoom_delta() == 1.0) {
            self.modified |= self.project.terrain.commit();
        }
        self.dialogs(&ctx);

        // Un clic peut changer ce qui était déjà dessiné, comme l'onglet choisi.
        let moved = |e: &egui::Event| matches!(e, egui::Event::PointerMoved(_));
        if ctx.input(|i| i.events.iter().any(|e| !moved(e))) {
            ctx.request_repaint();
        }

        if std::mem::take(&mut self.reload) {
            let mut guard = self.render.renderer.write();
            if let Some(r) = guard.callback_resources.get_mut::<TerrainRenderer>() {
                r.load(
                    &self.render.device,
                    &self.render.queue,
                    self.project.terrain.field(),
                );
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
