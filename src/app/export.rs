//! Fenêtre d'export : réglages, aperçu, puis écriture des fichiers.

use super::{EditorApp, Message, WARNING, number, parse_number};
use crate::drawing::{Drawing, Ink, Path as Trace};
use crate::heightfield::Heightfield;
use crate::heightmap::{self, Heightmap};
use crate::project;
use crate::stl::{self, Solid};
use crate::surface::Surface;
use crate::{hatch, layers};
use eframe::egui::{self, Color32, RichText};
use glam::Vec2;
use rayon::prelude::*;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Stl,
    Contours,
    Hatch,
    Heightmap,
}

impl Kind {
    pub const ALL: [(Self, &str); 4] = [
        (Self::Stl, "STL"),
        (Self::Contours, "Courbes de niveau"),
        (Self::Hatch, "Lignes parallèles"),
        (Self::Heightmap, "Heightmap"),
    ];

    /// Nom du format et extension du fichier.
    fn file(self) -> (&'static str, &'static str) {
        match self {
            Self::Stl => ("Fichier STL", "stl"),
            Self::Contours | Self::Hatch => ("Dessin SVG", "svg"),
            Self::Heightmap => ("Image PNG", "png"),
        }
    }
}

/// Présentation des courbes de niveau.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    Map,
    OneFile,
    ManyFiles,
}

const LAYOUTS: [(Layout, &str); 3] = [
    (Layout::OneFile, "Couches, un seul fichier"),
    (Layout::ManyFiles, "Couches, un fichier chacune"),
    (Layout::Map, "Carte, courbes superposées"),
];

/// Tout ce qui définit un export. Deux demandes égales donnent le même.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Request {
    Stl {
        cell_mm: f32,
        tolerance_mm: f32,
        base_mm: f32,
    },
    Contours(layers::Settings, Layout, f32),
    Hatch(hatch::Settings),
    Heightmap(heightmap::Settings),
}

/// Le terrain au moment où la fenêtre s'est ouverte.
pub(super) struct Snapshot {
    field: Heightfield,
    surface: OnceLock<Surface>,
}

impl Snapshot {
    fn surface(&self) -> Surface {
        self.surface
            .get_or_init(|| Surface::new(&self.field))
            .clone()
    }
}

/// Export calculé, prêt à montrer et à écrire.
#[derive(Clone)]
enum Output {
    Solid {
        solid: Arc<Solid>,
        tolerance_mm: f32,
        triangles: u64,
        image: egui::ColorImage,
    },
    Sheets(Arc<Vec<Sheet>>),
    /// Des lignes trop serrées pour être tracées.
    TooDense,
    Image(Arc<Heightmap>, egui::ColorImage),
}

struct Sheet {
    drawing: Drawing,
    /// Version allégée des traits pour l'écran, en morceaux avec leur
    /// encadrement.
    lines: Vec<(Ink, Vec<Vec2>, egui::Rect)>,
    /// Le dessin entier en image, quand il a trop de traits pour les dessiner
    /// un par un.
    image: Option<egui::ColorImage>,
}

/// Agrandissement jusqu'où l'image d'un dessin chargé reste nette.
const IMAGE_ZOOM: f32 = 2.0;

fn ink_color(ink: Ink) -> Color32 {
    match ink {
        Ink::Engrave => Color32::from_rgb(30, 60, 230),
        Ink::Cut => Color32::from_rgb(220, 20, 20),
    }
}

impl Sheet {
    fn new(drawing: Drawing) -> Self {
        // Invisible même en zoomant plusieurs fois.
        let tolerance = drawing.size.max_element() / 10_000.0;
        let lines = drawing
            .paths
            .par_iter()
            .flat_map_iter(|(ink, path)| {
                let mut line = path.simplified(tolerance).points;
                if path.closed {
                    line.extend(line.first().copied());
                }
                // Des morceaux courts : seuls ceux qu'on voit sont dessinés.
                let mut pieces = Vec::new();
                let mut start = 0;
                while start + 1 < line.len() {
                    let end = (start + 100).min(line.len());
                    let piece = Trace::open(line[start..end].to_vec());
                    let (lo, hi) = piece.bounds();
                    let corner = |p: Vec2| egui::pos2(p.x, p.y);
                    let bounds = egui::Rect::from_min_max(corner(lo), corner(hi));
                    pieces.push((*ink, piece.points, bounds));
                    start = end - 1;
                }
                pieces
            })
            .collect::<Vec<_>>();
        let points: usize = lines.iter().map(|l| l.1.len()).sum();
        let image = (points > 200_000).then(|| picture(&lines, drawing.size));
        Self {
            drawing,
            lines,
            image,
        }
    }
}

/// Dessine tous les traits dans une image.
fn picture(lines: &[(Ink, Vec<Vec2>, egui::Rect)], size: Vec2) -> egui::ColorImage {
    const SIDE: f32 = 1400.0;
    let scale = SIDE / size.max_element();
    let (w, h) = (
        (size.x * scale).ceil() as usize,
        (size.y * scale).ceil() as usize,
    );
    let mut pixels = vec![Color32::WHITE; w * h];
    for wanted in [Ink::Engrave, Ink::Cut] {
        // Part de chaque pixel couverte par cette couleur.
        let mut cover = vec![0.0f32; w * h];
        for (_, line, _) in lines.iter().filter(|l| l.0 == wanted) {
            for pair in line.windows(2) {
                let flip = |p: Vec2| Vec2::new(p.x, size.y - p.y) * scale - 0.5;
                let (a, b) = (flip(pair[0]), flip(pair[1]));
                let steps = (b - a).abs().max_element().max(1e-3);
                let count = steps.ceil() as usize;
                // Un trait un peu épais : l'aperçu réduit ensuite l'image.
                let weight = 1.8 * steps / count as f32;
                for i in 0..count {
                    let p = a.lerp(b, (i as f32 + 0.5) / count as f32).max(Vec2::ZERO);
                    let (x, y) = (p.x as usize, p.y as usize);
                    let t = p.fract();
                    for (dx, dy, part) in [
                        (0, 0, (1.0 - t.x) * (1.0 - t.y)),
                        (1, 0, t.x * (1.0 - t.y)),
                        (0, 1, (1.0 - t.x) * t.y),
                        (1, 1, t.x * t.y),
                    ] {
                        if x + dx < w && y + dy < h {
                            cover[(y + dy) * w + x + dx] += part * weight;
                        }
                    }
                }
            }
        }
        let ink = ink_color(wanted);
        for (pixel, cover) in pixels.iter_mut().zip(cover) {
            *pixel = pixel.lerp_to_gamma(ink, cover.min(1.0));
        }
    }
    egui::ColorImage::new([w, h], pixels)
}

impl Request {
    fn run(&self, snapshot: &Snapshot) -> Output {
        let sheets = |drawings: Vec<Drawing>| {
            Output::Sheets(Arc::new(drawings.into_iter().map(Sheet::new).collect()))
        };
        match self {
            Self::Stl {
                cell_mm,
                tolerance_mm,
                base_mm,
            } => {
                let solid = Solid::new(&snapshot.field, *cell_mm, *base_mm);
                let (width, height, shades) = solid.shaded(*tolerance_mm, 1600);
                Output::Solid {
                    triangles: solid.triangle_count(*tolerance_mm),
                    image: egui::ColorImage::from_gray([width, height], &shades),
                    solid: Arc::new(solid),
                    tolerance_mm: *tolerance_mm,
                }
            }
            Self::Contours(settings, layout, plate_mm) => {
                let surface = snapshot.surface();
                let size = surface.size();
                match layout {
                    Layout::Map => sheets(vec![layers::map(surface, settings, true)]),
                    Layout::OneFile => {
                        let stack = layers::stack(surface, settings);
                        sheets(vec![layers::side_by_side(&stack, *plate_mm)])
                    }
                    Layout::ManyFiles => {
                        let stack = layers::stack(surface, settings);
                        sheets(stack.iter().map(|l| layers::sheet(l, size)).collect())
                    }
                }
            }
            Self::Hatch(settings) => match hatch::lines(snapshot.surface(), settings) {
                Some(drawing) => sheets(vec![drawing]),
                None => Output::TooDense,
            },
            Self::Heightmap(settings) => {
                let map = Heightmap::new(&snapshot.field, settings);
                Output::Image(Arc::new(map), thumbnail(&snapshot.field, settings))
            }
        }
    }
}

fn thumbnail(field: &Heightfield, settings: &heightmap::Settings) -> egui::ColorImage {
    let small = heightmap::Settings {
        side: settings.side.min(1024),
        ..*settings
    };
    let map = Heightmap::new(field, &small);
    let bytes: Vec<u8> = map.shades.iter().map(|v| (v * 255.0) as u8).collect();
    egui::ColorImage::from_gray([map.width, map.height], &bytes)
}

pub(super) struct Computed {
    snapshot: Arc<Snapshot>,
    request: Request,
    output: Output,
}

struct Ready {
    request: Request,
    output: Output,
    texture: Option<egui::TextureHandle>,
}

/// Partie du dessin montrée par l'aperçu.
#[derive(Clone, Copy)]
struct View {
    /// Dimensions du dessin. Un dessin d'une autre taille se montre en entier.
    size: Vec2,
    center: Vec2,
    zoom: f32,
}

impl View {
    fn whole(size: Vec2) -> Self {
        Self {
            size,
            center: size * 0.5,
            zoom: 1.0,
        }
    }
}

pub(super) struct Exporter {
    /// Présent quand la fenêtre est ouverte.
    snapshot: Option<Arc<Snapshot>>,
    kind: Kind,
    cell_mm: Option<f32>,
    tolerance_mm: f32,
    contours: layers::Settings,
    hole_mm: f32,
    layout: Layout,
    plate_mm: f32,
    hatch: hatch::Settings,
    heightmap: heightmap::Settings,
    computing: bool,
    ready: Option<Ready>,
    /// Export à écrire dès que l'emplacement est choisi.
    chosen: Option<(Request, Output)>,
    /// Couche montrée quand il y a plusieurs fichiers.
    sheet: usize,
    view: View,
    pub progress: Option<Arc<AtomicU32>>,
}

impl Default for Exporter {
    fn default() -> Self {
        Self {
            snapshot: None,
            kind: Kind::Stl,
            cell_mm: None,
            tolerance_mm: 0.02,
            contours: Default::default(),
            hole_mm: 3.0,
            layout: Layout::OneFile,
            plate_mm: 600.0,
            hatch: Default::default(),
            heightmap: Default::default(),
            computing: false,
            ready: None,
            chosen: None,
            sheet: 0,
            view: View::whole(Vec2::ONE),
            progress: None,
        }
    }
}

impl Exporter {
    pub fn is_open(&self) -> bool {
        self.snapshot.is_some()
    }

    fn close(&mut self) {
        self.snapshot = None;
        self.ready = None;
        self.chosen = None;
    }

    fn request(&self, base_mm: f32) -> Request {
        match self.kind {
            Kind::Stl => Request::Stl {
                cell_mm: self.cell_mm.unwrap_or(0.2),
                tolerance_mm: self.tolerance_mm,
                base_mm,
            },
            Kind::Contours => Request::Contours(self.contours, self.layout, self.plate_mm),
            Kind::Hatch => Request::Hatch(self.hatch),
            Kind::Heightmap => Request::Heightmap(self.heightmap),
        }
    }
}

impl EditorApp {
    pub(super) fn start_export(&mut self, kind: Option<Kind>) {
        if self.export.progress.is_some() {
            return;
        }
        self.end_stroke();
        let field = self.project.terrain.field().clone();
        let export = &mut self.export;
        // Plus fin que le terrain, le fichier n'aurait rien de plus.
        let finest = field.spacing();
        export.cell_mm = Some(export.cell_mm.unwrap_or(0.2).max(finest));
        export.kind = kind.unwrap_or(export.kind);
        export.ready = None;
        export.snapshot = Some(Arc::new(Snapshot {
            field,
            surface: OnceLock::new(),
        }));
    }

    pub(super) fn export_computed(&mut self, computed: Computed) {
        let export = &mut self.export;
        export.computing = false;
        let current = export.snapshot.as_ref();
        if current.is_some_and(|s| Arc::ptr_eq(s, &computed.snapshot)) {
            export.ready = Some(Ready {
                request: computed.request,
                output: computed.output,
                texture: None,
            });
        }
    }

    pub(super) fn export_dialog(&mut self, ctx: &egui::Context) {
        let Some(snapshot) = self.export.snapshot.clone() else {
            return;
        };
        let export = &mut self.export;
        let mut choose = false;
        let base_before = self.project.base_mm;
        let screen = ctx.content_rect().size();
        let modal = egui::Modal::new(egui::Id::unique("export")).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Exporter");
                ui.add_space(12.0);
                for (kind, name) in Kind::ALL {
                    if ui.selectable_label(export.kind == kind, name).clicked() {
                        export.kind = kind;
                    }
                }
            });
            ui.separator();
            let side = (screen.x - 420.0).min(screen.y - 160.0).clamp(240.0, 720.0);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(300.0);
                    ui.set_min_height(side);
                    match export.kind {
                        Kind::Stl => stl_settings(ui, export, &snapshot, &mut self.project.base_mm),
                        Kind::Contours => contour_settings(ui, export, &snapshot),
                        Kind::Hatch => hatch_settings(ui, export),
                        Kind::Heightmap => heightmap_settings(ui, export, &snapshot),
                    }
                    let request = export.request(self.project.base_mm);
                    let ready = export.ready.as_ref().filter(|r| r.request == request);
                    ui.add_space(8.0);
                    match ready {
                        Some(ready) => summary(ui, &ready.output),
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Calcul en cours…");
                            });
                        }
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let name = if export.layout == Layout::ManyFiles
                            && export.kind == Kind::Contours
                        {
                            "Choisir le dossier…"
                        } else {
                            "Enregistrer…"
                        };
                        let button = egui::Button::new(name);
                        let usable = ready.is_some_and(|r| !matches!(r.output, Output::TooDense));
                        choose = ui.add_enabled(usable, button).clicked();
                        if ui.button("Annuler").clicked() {
                            ui.close();
                        }
                    });
                });
                ui.vertical(|ui| preview(ui, export, side));
            });
        });
        self.modified |= self.project.base_mm != base_before;

        // Le calcul attend la fin du geste sur un réglage.
        let request = export.request(self.project.base_mm);
        let known = export.ready.as_ref().is_some_and(|r| r.request == request);
        if !known && !export.computing && !ctx.input(|i| i.pointer.any_down()) {
            export.computing = true;
            let (tx, ctx) = (self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let output = request.run(&snapshot);
                let _ = tx.send(Message::ExportComputed(Computed {
                    snapshot,
                    request,
                    output,
                }));
                ctx.request_repaint();
            });
        }
        if modal.should_close() {
            export.close();
        } else if choose {
            self.choose_export_file(ctx);
        }
    }

    fn choose_export_file(&mut self, ctx: &egui::Context) {
        let Some(ready) = &self.export.ready else {
            return;
        };
        self.export.chosen = Some((ready.request, ready.output.clone()));
        let kind = self.export.kind;
        if kind == Kind::Contours && self.export.layout == Layout::ManyFiles {
            let dialog = rfd::AsyncFileDialog::new()
                .set_title("Dossier où ranger les couches")
                .pick_folder();
            return self.ask(ctx, dialog, Message::ExportTo);
        }
        let (format, extension) = kind.file();
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Exporter")
            .add_filter(format, &[extension])
            .set_file_name(format!("{}.{extension}", self.file_stem()));
        self.ask(ctx, dialog.save_file(), move |mut path| {
            if path.extension().is_none() {
                path.set_extension(extension);
            }
            Message::ExportTo(path)
        });
    }

    pub(super) fn export_to(&mut self, ctx: &egui::Context, path: PathBuf) {
        let Some((request, output)) = self.export.chosen.take() else {
            return;
        };
        let many = matches!(request, Request::Contours(_, Layout::ManyFiles, _));
        self.export.close();
        let progress = Arc::new(AtomicU32::new(0));
        self.export.progress = Some(progress.clone());
        let stem = self.file_stem();
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = if many {
                write_folder(&output, &path, &stem, &progress)
            } else {
                project::replace_file(&path, |file| {
                    write_file(&output, BufWriter::with_capacity(1 << 20, file), &progress)
                })
                .map(|()| path)
            };
            let _ = tx.send(Message::Exported(result.map_err(|e| e.to_string())));
            ctx.request_repaint();
        });
    }
}

fn write_file(output: &Output, mut out: impl Write, progress: &AtomicU32) -> io::Result<()> {
    match output {
        Output::TooDense => Err(io::Error::other("les lignes sont trop serrées")),
        Output::Solid {
            solid,
            tolerance_mm,
            ..
        } => solid.write(*tolerance_mm, &mut out, progress),
        Output::Sheets(sheets) => sheets[0].drawing.write_svg(&mut out),
        Output::Image(map, _) => {
            map.write_png(&mut out)?;
            out.flush()
        }
    }
}

/// Écrit un fichier par couche dans un nouveau dossier : rien n'est remplacé.
fn write_folder(
    output: &Output,
    parent: &Path,
    stem: &str,
    progress: &AtomicU32,
) -> io::Result<PathBuf> {
    let Output::Sheets(sheets) = output else {
        return Err(io::Error::other("aucune couche à écrire"));
    };
    let mut attempt = 1;
    let folder = loop {
        let suffix = if attempt > 1 {
            format!(" ({attempt})")
        } else {
            String::new()
        };
        let folder = parent.join(format!("{stem} - couches{suffix}"));
        match std::fs::create_dir(&folder) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => attempt += 1,
            result => break result.map(|()| folder)?,
        }
    };
    for (i, sheet) in sheets.iter().enumerate() {
        let file = std::fs::File::create(folder.join(sheet_name(stem, i, sheets.len())))?;
        sheet.drawing.write_svg(&mut BufWriter::new(file))?;
        progress.store(((i + 1) * 1000 / sheets.len()) as u32, Ordering::Relaxed);
    }
    Ok(folder)
}

/// Nom de fichier d'une couche, avec assez de zéros pour un tri correct.
fn sheet_name(stem: &str, index: usize, count: usize) -> String {
    let digits = count.to_string().len().max(2);
    format!("{stem} - couche {:0digits$}.svg", index + 1)
}

fn length(
    ui: &mut egui::Ui,
    name: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    speed: f32,
    decimals: usize,
) -> egui::Response {
    ui.label(name);
    let response = ui.add(
        egui::DragValue::new(value)
            .custom_parser(parse_number)
            .range(range)
            .speed(speed)
            .max_decimals(decimals)
            .suffix(" mm"),
    );
    ui.end_row();
    response
}

fn stl_settings(ui: &mut egui::Ui, export: &mut Exporter, snapshot: &Snapshot, base_mm: &mut f32) {
    ui.label("Une pièce fermée, prête pour le logiciel d'impression 3D.");
    ui.add_space(4.0);
    egui::Grid::new("stl").num_columns(2).show(ui, |ui| {
        let finest = snapshot.field.spacing();
        if let Some(cell) = &mut export.cell_mm {
            length(ui, "Finesse du maillage", cell, finest..=2.0, 0.01, 2)
                .on_hover_text("Taille des plus petits triangles");
        }
        length(
            ui,
            "Écart toléré",
            &mut export.tolerance_mm,
            0.0..=1.0,
            0.002,
            3,
        )
        .on_hover_text(
            "Le fichier ne s'éloigne jamais plus du relief. Un écart plus grand allège le fichier.",
        );
        length(
            ui,
            "Épaisseur sous le point bas",
            base_mm,
            0.4..=50.0,
            0.1,
            1,
        );
    });
}

fn contour_settings(ui: &mut egui::Ui, export: &mut Exporter, snapshot: &Snapshot) {
    ui.label("Les traits rouges se découpent, les bleus se gravent.");
    ui.add_space(4.0);
    let stacked = export.layout != Layout::Map;
    egui::ComboBox::from_id_salt("présentation")
        .width(220.0)
        .selected_text(
            LAYOUTS
                .iter()
                .find(|l| l.0 == export.layout)
                .map_or("", |l| l.1),
        )
        .show_ui(ui, |ui| {
            for (layout, name) in LAYOUTS {
                if ui
                    .selectable_value(&mut export.layout, layout, name)
                    .changed()
                {}
            }
        });
    let s = &mut export.contours;
    egui::Grid::new("courbes").num_columns(2).show(ui, |ui| {
        let step = if stacked {
            "Épaisseur de la plaque"
        } else {
            "Écart entre les courbes"
        };
        length(ui, step, &mut s.step_mm, 0.1..=50.0, 0.05, 2);
        length(ui, "Lissage", &mut s.smooth_mm, 0.0..=10.0, 0.05, 1)
            .on_hover_text("Adoucit les contours et efface les petits détails");
        length(
            ui,
            "Taille minimale",
            &mut s.smallest_mm,
            0.0..=50.0,
            0.1,
            1,
        )
        .on_hover_text("Les morceaux et les trous plus petits sont ignorés");
        if export.layout == Layout::OneFile {
            length(
                ui,
                "Largeur de la planche",
                &mut export.plate_mm,
                100.0..=3000.0,
                5.0,
                0,
            );
        }
    });
    if stacked {
        ui.checkbox(&mut s.outline, "Graver le contour de la couche suivante");
        ui.checkbox(&mut s.number, "Graver le numéro de chaque couche");
        ui.horizontal(|ui| {
            let mut holes = s.holes_mm.is_some();
            ui.checkbox(&mut holes, "Trous de centrage").on_hover_text(
                "Deux trous alignés d'une couche à l'autre, cachés sous la dernière",
            );
            ui.add_enabled(
                holes,
                egui::DragValue::new(&mut export.hole_mm)
                    .custom_parser(parse_number)
                    .range(0.5..=20.0)
                    .speed(0.05)
                    .max_decimals(1)
                    .suffix(" mm"),
            );
            s.holes_mm = holes.then_some(export.hole_mm);
        });
    }
    let (lo, hi) = snapshot.field.min_max();
    let count = layers::layer_count(hi - lo, s.step_mm);
    let shown = count.min(layers::MAX_LAYERS);
    let text = if stacked {
        format!(
            "{shown} couches, {} mm une fois empilées",
            number(shown as f32 * s.step_mm, 1)
        )
    } else {
        format!("{} hauteurs", shown - 1)
    };
    ui.label(text);
    if count > shown {
        ui.colored_label(
            WARNING,
            "Trop de couches : le haut du terrain serait coupé. Augmentez l'épaisseur.",
        );
    } else if count == 1 {
        ui.colored_label(
            WARNING,
            "Le dénivelé tient dans une seule couche : il n'y a aucune courbe.",
        );
    }
}

fn hatch_settings(ui: &mut egui::Ui, export: &mut Exporter) {
    ui.label(
        "L'écart est mesuré sur le relief : vues de dessus, les lignes se serrent dans les pentes.",
    );
    ui.add_space(4.0);
    let s = &mut export.hatch;
    egui::Grid::new("lignes").num_columns(2).show(ui, |ui| {
        length(
            ui,
            "Écart entre les lignes",
            &mut s.spacing_mm,
            0.2..=50.0,
            0.02,
            2,
        );
        ui.label("Hauteurs multipliées par");
        ui.add(
            egui::DragValue::new(&mut s.height_scale)
                .custom_parser(|text| parse_number(text.trim_start_matches(['×', 'x', 'X'])))
                .range(1.0..=100.0)
                .speed(0.1)
                .max_decimals(1)
                .prefix("×"),
        )
        .on_hover_text(
            "Exagère le relief, pour cet export seulement : les lignes se serrent et se courbent plus",
        );
        ui.end_row();
        ui.label("Direction");
        ui.add(
            egui::DragValue::new(&mut s.angle_deg)
                .custom_parser(parse_number)
                .range(0.0..=180.0)
                .max_decimals(1)
                .suffix("°"),
        );
        ui.end_row();
        length(ui, "Lissage", &mut s.smooth_mm, 0.0..=20.0, 0.05, 1).on_hover_text(
            "Ignore les détails plus petits. Sans lissage, un sol rugueux resserre toutes les lignes.",
        );
        ui.label("Ligne droite");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut s.start, hatch::Start::Middle, "au milieu");
            ui.selectable_value(&mut s.start, hatch::Start::Edge, "au bord");
        })
        .response
        .on_hover_text("Les autres lignes se courbent à partir de celle-ci");
        ui.end_row();
    });
    ui.checkbox(&mut s.frame, "Découper le tour du terrain");
}

fn heightmap_settings(ui: &mut egui::Ui, export: &mut Exporter, snapshot: &Snapshot) {
    ui.label("Une image en niveaux de gris : le point haut est blanc, le point bas noir.");
    ui.add_space(4.0);
    let s = &mut export.heightmap;
    let field = &snapshot.field;
    let native = field.cols().max(field.rows());
    egui::Grid::new("heightmap").num_columns(2).show(ui, |ui| {
        ui.label("Grand côté");
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut s.side)
                    .custom_parser(parse_number)
                    .range(64..=8192)
                    .speed(4)
                    .suffix(" px"),
            );
            if ui
                .button("Terrain")
                .on_hover_text("Un pixel par point du terrain")
                .clicked()
            {
                s.side = native.clamp(64, 8192);
            }
        });
        ui.end_row();
        ui.label("Précision");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut s.deep, true, "16 bits");
            ui.selectable_value(&mut s.deep, false, "8 bits");
        });
        ui.end_row();
    });
    ui.checkbox(&mut s.inverted, "Inverser : le point haut est noir");
}

/// Ce que contiendra le fichier.
fn summary(ui: &mut egui::Ui, output: &Output) {
    match output {
        Output::TooDense => {
            ui.colored_label(
                WARNING,
                "Les lignes sont trop serrées pour être tracées. Augmentez l'écart ou le \
                 lissage, ou réduisez le multiplicateur.",
            );
        }
        Output::Solid {
            solid, triangles, ..
        } => {
            let d = solid.dimensions();
            ui.label(format!(
                "Pièce de {} × {} × {} mm",
                number(d.x, 1),
                number(d.y, 1),
                number(d.z, 1)
            ));
            ui.label(format!(
                "{} triangles, {} Mo",
                thousands(*triangles),
                number(stl::file_size(*triangles) as f32 / 1e6, 1)
            ));
            if *triangles > 5_000_000 {
                ui.colored_label(
                    WARNING,
                    "Ce fichier risque d'être trop lourd pour votre logiciel d'impression. \
                     Augmentez l'écart toléré.",
                );
            }
        }
        Output::Sheets(sheets) => {
            let size = sheets[0].drawing.size;
            let count = if sheets.len() > 1 {
                format!("{} fichiers de ", sheets.len())
            } else {
                "Dessin de ".into()
            };
            ui.label(format!(
                "{count}{} × {} mm",
                number(size.x, 1),
                number(size.y, 1)
            ));
            let total = |ink| {
                let mm: f32 = sheets.iter().map(|s| s.drawing.length(ink)).sum();
                number(mm / 1000.0, 1)
            };
            ui.label(format!(
                "{} m à graver, {} m à découper",
                total(Ink::Engrave),
                total(Ink::Cut)
            ));
            // Écart moyen entre les traits, vu de dessus.
            let engraved: f32 = sheets.iter().map(|s| s.drawing.length(Ink::Engrave)).sum();
            let gap = size.element_product() * sheets.len() as f32 / engraved.max(1.0);
            if gap < 0.15 {
                ui.colored_label(
                    WARNING,
                    format!(
                        "Les traits sont à {} mm l'un de l'autre en moyenne : ils risquent de se \
                         toucher.",
                        number(gap, 2)
                    ),
                );
            }
        }
        Output::Image(map, _) => {
            ui.label(format!("{} × {} pixels", map.width, map.height));
            ui.label(format!(
                "De {} à {} mm. Notez ces hauteurs : l'image seule ne les montre pas.",
                number(map.range.0, 2),
                number(map.range.1, 2)
            ));
        }
    }
}

fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{a0}');
        }
        out.push(c);
    }
    out
}

/// Montre une image sur toute la feuille.
fn whole_image(
    ctx: &egui::Context,
    painter: &egui::Painter,
    texture: &mut Option<egui::TextureHandle>,
    image: &egui::ColorImage,
    paper: egui::Rect,
) {
    let options = egui::TextureOptions::LINEAR;
    let texture = texture.get_or_insert_with(|| ctx.load_texture("aperçu", image.clone(), options));
    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    painter.image(texture.id(), paper, uv, Color32::WHITE);
}

/// Aperçu : la molette agrandit, un glissement déplace.
fn preview(ui: &mut egui::Ui, export: &mut Exporter, side: f32) {
    let (rect, response) =
        ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::click_and_drag());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 4.0, Color32::from_gray(60));
    let Some(ready) = &mut export.ready else {
        return;
    };
    // L'aperçu d'un autre onglet n'a rien à faire ici.
    let size = match (&ready.request, export.kind, &ready.output) {
        (Request::Contours(..), Kind::Contours, Output::Sheets(sheets))
        | (Request::Hatch(_), Kind::Hatch, Output::Sheets(sheets)) => {
            export.sheet = export.sheet.min(sheets.len() - 1);
            sheets[export.sheet].drawing.size
        }
        (_, Kind::Heightmap, Output::Image(map, _)) => {
            Vec2::new(map.width as f32, map.height as f32)
        }
        (_, Kind::Stl, Output::Solid { image, .. }) => {
            Vec2::new(image.width() as f32, image.height() as f32)
        }
        _ => return,
    };

    let fit = (side - 24.0) / size.max_element();
    let mut view = export.view;
    if view.size != size || response.double_clicked() {
        view = View::whole(size);
    }
    let flip = |v: egui::Vec2| Vec2::new(v.x, -v.y);
    if response.dragged() {
        view.center -= flip(response.drag_delta()) / (fit * view.zoom);
    }
    if let Some(pointer) = response.hover_pos() {
        let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
        let factor = (scroll * 0.004).exp() * pinch;
        if factor != 1.0 {
            // Le point sous le curseur ne bouge pas.
            let offset = flip(pointer - rect.center()) / fit;
            let under = view.center + offset / view.zoom;
            view.zoom = (view.zoom * factor).clamp(1.0, 60.0);
            view.center = under - offset / view.zoom;
        }
    }
    view.center = view.center.clamp(Vec2::ZERO, size);
    export.view = view;
    let (center, scale) = (view.center, fit * view.zoom);

    let place = |p: Vec2| rect.center() + egui::vec2(p.x - center.x, center.y - p.y) * scale;
    let paper = egui::Rect::from_two_pos(place(Vec2::ZERO), place(size));
    match &ready.output {
        Output::TooDense => {}
        Output::Image(_, image) | Output::Solid { image, .. } => {
            whole_image(ui.ctx(), &painter, &mut ready.texture, image, paper);
        }
        Output::Sheets(sheets) => {
            painter.rect_filled(paper, 0.0, Color32::WHITE);
            let sheet = &sheets[export.sheet];
            // Une seule texture suffit : une couche n'a jamais autant de traits.
            let image = sheet.image.as_ref().filter(|_| sheets.len() == 1);
            let lines = match image.filter(|_| view.zoom <= IMAGE_ZOOM) {
                Some(image) => {
                    whole_image(ui.ctx(), &painter, &mut ready.texture, image, paper);
                    &[]
                }
                None => sheet.lines.as_slice(),
            };
            for (ink, line, bounds) in lines {
                let corner = |p: egui::Pos2| place(Vec2::new(p.x, p.y));
                let shown = egui::Rect::from_two_pos(corner(bounds.min), corner(bounds.max));
                if !shown.expand(1.0).intersects(rect) {
                    continue;
                }
                let points = line.iter().map(|&p| place(p)).collect();
                painter.line(points, egui::Stroke::new(1.0, ink_color(*ink)));
            }
        }
    }

    ui.horizontal(|ui| {
        if let Output::Sheets(sheets) = &ready.output
            && sheets.len() > 1
        {
            let last = sheets.len();
            if ui.button("<").clicked() {
                export.sheet = export.sheet.saturating_sub(1);
            }
            let mut shown = export.sheet + 1;
            ui.add(
                egui::DragValue::new(&mut shown)
                    .range(1..=last)
                    .prefix("Couche ")
                    .suffix(format!(" / {last}")),
            );
            export.sheet = shown - 1;
            if ui.button(">").clicked() {
                export.sheet = (export.sheet + 1).min(last - 1);
            }
            ui.add_space(8.0);
        }
        ui.label(
            RichText::new("Molette : zoom. Glisser : déplacer. Double clic : tout voir.").weak(),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_sort_in_the_layer_order() {
        assert_eq!(sheet_name("Mont", 0, 9), "Mont - couche 01.svg");
        assert_eq!(sheet_name("Mont", 41, 120), "Mont - couche 042.svg");
        assert_eq!(thousands(1_234_567), "1\u{a0}234\u{a0}567");
        assert_eq!(thousands(999), "999");
    }

    #[test]
    fn layers_go_to_a_new_folder_each_time() {
        let data = (0..101 * 101).map(|i| (i % 101) as f32 * 0.1).collect();
        let snapshot = Snapshot {
            field: Heightfield::from_data(101, 101, 1.0, data),
            surface: OnceLock::new(),
        };
        let request = Request::Contours(Default::default(), Layout::ManyFiles, 600.0);
        let output = request.run(&snapshot);
        let parent = tempfile::tempdir().unwrap();
        let write = || write_folder(&output, parent.path(), "Pente", &AtomicU32::new(0)).unwrap();
        let (a, b) = (write(), write());
        assert_ne!(a, b);
        let mut names: Vec<String> = std::fs::read_dir(b)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names.len(), 4);
        assert_eq!(names[3], "Pente - couche 04.svg");
    }
}
