//! Mode « Points » : poser, déplacer et régler des points, des droites et des
//! ondes.

use super::{EditorApp, length_slider, number, parse_number, percent_slider};
use crate::elements::{
    Bump, Combine, Curve, Effect, Element, Layer, MAX_ELEMENTS, MAX_HEIGHT_MM, MAX_RADIUS_MM,
    MAX_WAVELENGTH_MM, MIN_RADIUS_MM, MIN_WAVELENGTH_MM, Origin, Wave, WaveShape,
};
use eframe::egui::{self, Color32, RichText, Stroke};
use glam::Vec2;

/// Une droite plus courte est un clic sans glissement.
const SHORTEST_LINE_MM: f32 = 1.0;
/// Distance à la souris où un élément est attrapé, en points d'écran.
const GRAB: f32 = 10.0;

const ACCENT: Color32 = Color32::from_rgb(255, 170, 60);
const PLAIN: Color32 = Color32::from_rgb(240, 240, 240);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Handle {
    Whole,
    /// Une extrémité d'une droite.
    End(usize),
}

pub(super) struct Drag {
    index: usize,
    handle: Handle,
    last: Vec2,
}

/// Outil de pose et sélection.
#[derive(Default)]
pub(super) struct Editor {
    pub selected: Option<usize>,
    pub drag: Option<Drag>,
    /// Le bouton était déjà enfoncé à l'image précédente.
    pressed: bool,
    add_line: bool,
    add_wave: bool,
    /// Réglages du prochain élément posé.
    bump: Bump,
    wave: Wave,
}

impl Editor {
    pub fn after_undo(&mut self, layer: &Layer) {
        self.drag = None;
        self.selected = self.selected.filter(|&i| i < layer.elements.len());
    }

    fn effect(&self) -> Effect {
        if self.add_wave {
            Effect::Wave(self.wave)
        } else {
            Effect::Bump(self.bump)
        }
    }

    /// Le prochain élément reprend les derniers réglages choisis.
    fn remember(&mut self, effect: Effect) {
        match effect {
            Effect::Bump(b) => self.bump = b,
            Effect::Wave(w) => self.wave = w,
        }
    }
}

impl EditorApp {
    fn selected_element(&self) -> Option<Element> {
        let index = self.elements.selected?;
        self.project.terrain.layer().elements.get(index).copied()
    }

    fn edit_elements(&mut self, edit: impl FnOnce(&mut Layer)) {
        let dirty = self.project.terrain.edit_layer(edit);
        self.changed(dirty);
    }

    pub(super) fn remove_selected(&mut self) {
        self.elements.drag = None;
        if let Some(index) = self.elements.selected.take() {
            self.end_stroke();
            self.edit_elements(|l| {
                l.elements.remove(index);
            });
        }
    }

    /// Ctrl + molette : rayon d'une bosse ou longueur d'une onde.
    pub(super) fn resize_selected(&mut self, factor: f32) {
        let mut effect = match self.selected_element() {
            Some(e) => e.effect,
            None => self.elements.effect(),
        };
        match &mut effect {
            Effect::Bump(b) => {
                b.radius_mm = (b.radius_mm * factor).clamp(MIN_RADIUS_MM, MAX_RADIUS_MM);
            }
            Effect::Wave(w) => {
                w.wavelength_mm =
                    (w.wavelength_mm * factor).clamp(MIN_WAVELENGTH_MM, MAX_WAVELENGTH_MM);
            }
        }
        self.elements.remember(effect);
        if let Some(index) = self.elements.selected {
            self.edit_elements(|l| l.elements[index].effect = effect);
        }
    }

    // --- Souris ---------------------------------------------------------

    /// Élément sous la souris. Les poignées passent avant le corps des droites.
    fn element_at(&self, view: egui::Rect, mouse: egui::Pos2) -> Option<(usize, Handle)> {
        let elements = &self.project.terrain.layer().elements;
        let mut best: Option<(f32, usize, Handle)> = None;
        let mut offer = |distance: f32, index: usize, handle: Handle| {
            if distance < GRAB && best.is_none_or(|b| distance < b.0) {
                best = Some((distance, index, handle));
            }
        };
        for (i, e) in elements.iter().enumerate() {
            let line = matches!(e.origin, Origin::Line { .. });
            for (end, p) in e.origin.ends().into_iter().enumerate() {
                if let Some(p) = self.on_screen(view, p) {
                    let handle = if line {
                        Handle::End(end)
                    } else {
                        Handle::Whole
                    };
                    offer(p.distance(mouse), i, handle);
                }
            }
        }
        if best.is_none() {
            for (i, e) in elements.iter().enumerate() {
                let path = self.line_path(&e.origin);
                let screen: Vec<_> = path
                    .iter()
                    .filter_map(|&p| self.on_screen(view, p))
                    .collect();
                for pair in screen.windows(2) {
                    let nearest = Origin::line(
                        Vec2::new(pair[0].x, pair[0].y),
                        Vec2::new(pair[1].x, pair[1].y),
                    );
                    let d = nearest.distance(Vec2::new(mouse.x, mouse.y));
                    if best.is_none_or(|b| d < b.0) && d < GRAB * 0.7 {
                        best = Some((d, i, Handle::Whole));
                    }
                }
            }
        }
        best.map(|(_, index, handle)| (index, handle))
    }

    /// Position du plan visée par la souris, même en dehors du terrain.
    fn plane_position(&self, view: egui::Rect, mouse: egui::Pos2) -> Option<Vec2> {
        let (origin, dir) = self.ray(view, mouse);
        if let Some(p) = self.project.terrain.field().raycast(origin, dir) {
            return Some(p.truncate());
        }
        let t = -origin.z / dir.z;
        let p = (origin + dir * t).truncate();
        (dir.z < -1e-3 && p.abs().max_element() < 2000.0).then_some(p)
    }

    pub(super) fn use_elements(
        &mut self,
        ui: &egui::Ui,
        view: egui::Rect,
        response: &egui::Response,
        primary: bool,
    ) {
        let was_pressed = std::mem::replace(&mut self.elements.pressed, primary);
        // Un clic rapide peut commencer et finir dans la même image.
        let started = !was_pressed && (primary || response.clicked());
        let (origin, latest, straight) = ui.input(|i| {
            let latest = i.pointer.interact_pos();
            (
                i.pointer.press_origin().or(latest),
                latest,
                i.modifiers.shift,
            )
        });
        if started && let Some(mouse) = origin {
            self.end_stroke();
            if let Some(p) = self.plane_position(view, mouse) {
                self.press_element(view, mouse, p);
            }
        }
        if self.elements.drag.is_some() {
            // Le panneau, déjà dessiné, montre ces changements à l'image suivante.
            ui.ctx().request_repaint();
        }
        // Le glissement continue hors de la vue, et jusqu'au relâchement.
        if let Some(p) = latest.and_then(|mouse| self.plane_position(view, mouse)) {
            self.drag_element(p, straight);
        }
        if !primary {
            self.drop_element();
            if let Some(mouse) = response.hover_pos() {
                ui.ctx()
                    .set_cursor_icon(match self.element_at(view, mouse) {
                        Some(_) => egui::CursorIcon::Grab,
                        None => egui::CursorIcon::Crosshair,
                    });
            }
        }
    }

    fn drag_element(&mut self, p: Vec2, straight: bool) {
        let Some(drag) = &mut self.elements.drag else {
            return;
        };
        let (index, handle, by) = (drag.index, drag.handle, p - drag.last);
        drag.last = p;
        if by == Vec2::ZERO {
            return;
        }
        self.edit_elements(|l| {
            let origin = &mut l.elements[index].origin;
            match (handle, origin) {
                (Handle::End(end), Origin::Line { a, b, .. }) => {
                    let (moved, fixed) = if end == 0 { (a, b) } else { (b, a) };
                    let fixed = Vec2::from(*fixed);
                    *moved = if straight { align(fixed, p) } else { p }.into();
                }
                (_, origin) => origin.translate(by),
            }
        });
    }

    fn press_element(&mut self, view: egui::Rect, mouse: egui::Pos2, p: Vec2) {
        if let Some((index, handle)) = self.element_at(view, mouse) {
            self.elements.selected = Some(index);
            self.elements.drag = Some(Drag {
                index,
                handle,
                last: p,
            });
            if let Some(e) = self.selected_element() {
                self.elements.remember(e.effect);
            }
            return;
        }
        let index = self.project.terrain.layer().elements.len();
        if index >= MAX_ELEMENTS {
            self.status = "Le nombre maximal d'éléments est atteint.".into();
            return;
        }
        let (origin, handle) = if self.elements.add_line {
            (Origin::line(p, p), Handle::End(1))
        } else {
            (Origin::Point(p.into()), Handle::Whole)
        };
        let effect = self.elements.effect();
        self.edit_elements(|l| l.elements.push(Element { origin, effect }));
        self.elements.selected = Some(index);
        self.elements.drag = Some(Drag {
            index,
            handle,
            last: p,
        });
    }

    fn drop_element(&mut self) {
        let Some(drag) = self.elements.drag.take() else {
            return;
        };
        let too_short = self
            .project
            .terrain
            .layer()
            .elements
            .get(drag.index)
            .is_some_and(|e| {
                let [a, b] = e.origin.ends();
                matches!(e.origin, Origin::Line { .. }) && a.distance(b) < SHORTEST_LINE_MM
            });
        if too_short {
            self.elements.selected = None;
            self.edit_elements(|l| {
                l.elements.remove(drag.index);
            });
            self.status = "Glissez la souris pour tracer une droite.".into();
        }
        self.end_stroke();
    }

    // --- Dessin ---------------------------------------------------------

    /// Points à relier pour dessiner une droite, prolongée si besoin jusqu'aux
    /// bords du terrain. Vide pour un point.
    fn line_path(&self, origin: &Origin) -> Vec<Vec2> {
        match *origin {
            Origin::Point(_) => Vec::new(),
            Origin::Line { a, b, endless } => {
                let (a, b) = (Vec2::from(a), Vec2::from(b));
                if !endless {
                    return vec![a, b];
                }
                let field = self.project.terrain.field();
                clip_line(a, b, Vec2::new(field.width_mm(), field.depth_mm()))
                    .map_or_else(|| vec![a, b], |(c, d)| vec![c, d])
            }
        }
    }

    pub(super) fn draw_elements(&self, painter: &egui::Painter, view: egui::Rect) {
        for (i, e) in self.project.terrain.layer().elements.iter().enumerate() {
            let selected = self.elements.selected == Some(i);
            let color = if selected { ACCENT } else { PLAIN };
            let width = if selected { 2.5 } else { 1.5 };
            if selected && let Some(reach) = e.effect.reach_mm() {
                let stroke = Stroke::new(1.0, ACCENT.gamma_multiply(0.7));
                for path in self.outline(&e.origin, reach) {
                    self.draw_path(painter, view, &path, stroke);
                }
            }
            let path = self.line_path(&e.origin);
            // Un liseré sombre reste lisible sur les couleurs claires.
            let shade = Stroke::new(width + 2.0, Color32::from_black_alpha(120));
            self.draw_path(painter, view, &path, shade);
            self.draw_path(painter, view, &path, Stroke::new(width, color));
            let ends = e.origin.ends();
            let count = if path.is_empty() { 1 } else { 2 };
            for p in ends.iter().take(count) {
                let Some(p) = self.on_screen(view, *p) else {
                    continue;
                };
                painter.circle(p, 6.0, color, Stroke::new(1.5, Color32::BLACK));
                if matches!(e.effect, Effect::Wave(_)) {
                    painter.circle_stroke(p, 10.0, Stroke::new(1.5, color));
                }
            }
        }
    }

    /// Limite de diffusion autour d'un élément.
    fn outline(&self, origin: &Origin, reach: f32) -> Vec<Vec<Vec2>> {
        let [a, b] = origin.ends();
        let along = (b - a).normalize_or_zero();
        if matches!(origin, Origin::Line { endless: true, .. }) {
            let field = self.project.terrain.field();
            let size = Vec2::new(field.width_mm(), field.depth_mm());
            return [reach, -reach]
                .into_iter()
                .filter_map(|r| {
                    let shift = along.perp() * r;
                    clip_line(a + shift, b + shift, size).map(|(c, d)| vec![c, d])
                })
                .collect();
        }
        const HALF: usize = 32;
        let start = along.perp().to_angle();
        let arc = |center: Vec2, from: f32| {
            (0..=HALF).map(move |i| {
                let angle = from + std::f32::consts::PI * i as f32 / HALF as f32;
                center + Vec2::from_angle(angle) * reach
            })
        };
        let mut path: Vec<Vec2> = arc(a, start)
            .chain(arc(b, start + std::f32::consts::PI))
            .collect();
        path.push(path[0]);
        vec![path]
    }

    // --- Panneau --------------------------------------------------------

    pub(super) fn elements_panel(&mut self, ui: &mut egui::Ui) {
        ui.strong("Ajouter");
        let editor = &mut self.elements;
        let mut picked = false;
        ui.horizontal(|ui| {
            picked |= ui
                .selectable_value(&mut editor.add_line, false, "Point")
                .clicked();
            picked |= ui
                .selectable_value(&mut editor.add_line, true, "Droite")
                .clicked();
        });
        ui.horizontal(|ui| {
            picked |= ui
                .selectable_value(&mut editor.add_wave, false, "Bosse ou creux")
                .clicked();
            picked |= ui
                .selectable_value(&mut editor.add_wave, true, "Onde")
                .clicked();
        });
        if picked {
            // Les réglages montrés deviennent ceux du prochain élément.
            editor.selected = None;
        }
        let hint = if editor.add_line {
            "Glissez sur le plan pour tracer une droite."
        } else {
            "Cliquez sur le plan pour poser un point."
        };
        ui.label(RichText::new(hint).weak());
        let mut flat = self.camera.flat;
        if ui.checkbox(&mut flat, "Vue de dessus  (V)").changed() {
            self.set_flat_view(flat);
        }

        ui.add_space(4.0);
        ui.separator();
        match self.selected_element() {
            Some(before) => {
                let index = self.elements.selected.unwrap_or_default();
                ui.strong(format!("{} (choisi)", title(index, &before)));
                let mut e = before;
                effect_editor(ui, &mut e.effect);
                origin_editor(ui, &mut e.origin);
                if e != before && e.is_valid() {
                    self.elements.remember(e.effect);
                    self.edit_elements(|l| l.elements[index] = e);
                }
                ui.horizontal(|ui| {
                    if ui
                        .button("Supprimer")
                        .on_hover_text("Touche Suppr")
                        .clicked()
                    {
                        self.remove_selected();
                    }
                    if ui.button("Dupliquer").clicked() {
                        self.end_stroke();
                        let mut copy = e;
                        copy.origin.translate(Vec2::splat(10.0));
                        self.edit_elements(|l| l.elements.push(copy));
                        let last = self.project.terrain.layer().elements.len() - 1;
                        self.elements.selected = Some(last);
                    }
                });
            }
            None => {
                ui.strong("Réglages du prochain");
                let mut effect = self.elements.effect();
                effect_editor(ui, &mut effect);
                self.elements.remember(effect);
            }
        }
        self.elements_list(ui);
    }

    fn elements_list(&mut self, ui: &mut egui::Ui) {
        let layer = self.project.terrain.layer();
        let count = layer.elements.len();
        if count == 0 {
            return;
        }
        let bumps = layer
            .elements
            .iter()
            .filter(|e| matches!(e.effect, Effect::Bump(_)))
            .count();
        let mut combine = layer.combine;
        let mut choice = None;
        ui.add_space(4.0);
        egui::CollapsingHeader::new(format!("Éléments posés ({count})"))
            .id_salt("éléments")
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("liste")
                    .max_height(130.0)
                    .show_rows(ui, 18.0, count, |ui, rows| {
                        ui.set_min_width(ui.available_width());
                        for i in rows {
                            let on = self.elements.selected == Some(i);
                            if ui
                                .selectable_label(on, title(i, &layer.elements[i]))
                                .clicked()
                            {
                                choice = Some(i);
                            }
                        }
                    });
            });
        if bumps > 1 {
            ui.label("Bosses qui se recouvrent");
            ui.selectable_value(&mut combine, Combine::Add, "Leurs hauteurs s'ajoutent");
            ui.selectable_value(&mut combine, Combine::Strongest, "La plus haute l'emporte");
        }
        if combine != layer.combine {
            self.end_stroke();
            self.edit_elements(|l| l.combine = combine);
        }
        if choice.is_some() {
            self.elements.selected = choice;
        }
    }
}

fn title(index: usize, e: &Element) -> String {
    let shape = match e.origin {
        Origin::Point(_) => "Point",
        Origin::Line { .. } => "Droite",
    };
    let effect = match e.effect {
        Effect::Bump(b) if b.height_mm < 0.0 => {
            format!("creux {} mm", number(b.height_mm, 1))
        }
        Effect::Bump(b) => format!("bosse {} mm", number(b.height_mm, 1)),
        Effect::Wave(w) => format!("onde {} mm", number(w.wavelength_mm, 1)),
    };
    format!("{}. {shape}, {effect}", index + 1)
}

/// Ramène `p` sur la direction multiple de 15° la plus proche.
fn align(from: Vec2, p: Vec2) -> Vec2 {
    let v = p - from;
    let step = 15f32.to_radians();
    let direction = Vec2::from_angle((v.to_angle() / step).round() * step);
    from + direction * v.dot(direction)
}

/// Partie d'une droite sans fin qui traverse un rectangle posé à l'origine.
fn clip_line(a: Vec2, b: Vec2, size: Vec2) -> Option<(Vec2, Vec2)> {
    let v = (b - a).try_normalize()?;
    let (mut near, mut far) = (f32::NEG_INFINITY, f32::INFINITY);
    for k in 0..2 {
        if v[k].abs() < 1e-6 {
            if a[k] < 0.0 || a[k] > size[k] {
                return None;
            }
            continue;
        }
        let (s, t) = (-a[k] / v[k], (size[k] - a[k]) / v[k]);
        near = near.max(s.min(t));
        far = far.min(s.max(t));
    }
    (near < far).then(|| (a + v * near, a + v * far))
}

fn height_slider(ui: &mut egui::Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>) {
    let response = ui.add(
        egui::Slider::new(value, range)
            .clamping(egui::SliderClamping::Never)
            .custom_parser(parse_number)
            .fixed_decimals(1)
            .suffix(" mm"),
    );
    // Sans geste, une hauteur interpolée au-delà reste telle quelle.
    if response.changed() {
        *value = value.clamp(-MAX_HEIGHT_MM, MAX_HEIGHT_MM);
    }
}

fn effect_editor(ui: &mut egui::Ui, effect: &mut Effect) {
    match effect {
        Effect::Bump(b) => {
            ui.label("Hauteur").on_hover_text("Négative pour creuser");
            height_slider(ui, &mut b.height_mm, -60.0..=60.0);
            ui.label("Rayon de diffusion")
                .on_hover_text("De chaque côté pour une droite. Ctrl + molette");
            length_slider(ui, &mut b.radius_mm, MIN_RADIUS_MM..=MAX_RADIUS_MM);
            ui.label("Courbe de diffusion");
            ui.horizontal_wrapped(|ui| {
                for (curve, name) in [
                    (Curve::Soft, "Douce"),
                    (Curve::Linear, "Linéaire"),
                    (Curve::Dome, "Dôme"),
                    (Curve::Peak, "Pic"),
                    (Curve::Plateau, "Plateau"),
                ] {
                    ui.selectable_value(&mut b.curve, curve, name);
                }
                let free = matches!(b.curve, Curve::Custom(_));
                if ui.selectable_label(free, "Libre").clicked() {
                    b.curve = Curve::Custom(b.curve.handles());
                }
            });
            curve_plot(ui, &mut b.curve);
        }
        Effect::Wave(w) => {
            ui.label("Longueur d'onde").on_hover_text("Ctrl + molette");
            length_slider(
                ui,
                &mut w.wavelength_mm,
                MIN_WAVELENGTH_MM..=MAX_WAVELENGTH_MM,
            );
            ui.label("Amplitude")
                .on_hover_text("Hauteur des crêtes au départ, et profondeur des creux");
            height_slider(ui, &mut w.amplitude_mm, 0.0..=30.0);
            ui.label("Forme");
            ui.horizontal_wrapped(|ui| {
                for (shape, name) in [
                    (WaveShape::Sine, "Sinus"),
                    (WaveShape::Triangle, "Triangle"),
                    (WaveShape::Square, "Carrée"),
                    (WaveShape::Sawtooth, "Dents de scie"),
                ] {
                    ui.selectable_value(&mut w.shape, shape, name);
                }
            });
            ui.label("Atténuation par longueur d'onde")
                .on_hover_text("Part de la hauteur perdue à chaque longueur d'onde. Une valeur négative amplifie l'onde");
            percent_slider(ui, &mut w.damping, -1.0..=0.99);
            ui.label("Décalage")
                .on_hover_text("0 % : une crête au départ. 50 % : un creux");
            percent_slider(ui, &mut w.phase, 0.0..=1.0);
            let mut stops = w.reach_mm.is_some();
            if ui.checkbox(&mut stops, "Arrêter à une distance").changed() {
                w.reach_mm = stops.then_some(100.0);
            }
            if let Some(reach) = &mut w.reach_mm {
                length_slider(ui, reach, 1.0..=750.0);
            }
            wave_plot(ui, w);
        }
    }
}

fn origin_editor(ui: &mut egui::Ui, origin: &mut Origin) {
    let position = |ui: &mut egui::Ui, name: &str, p: &mut [f32; 2]| {
        ui.horizontal(|ui| {
            ui.label(name);
            for (axis, value) in ["X ", "Y "].into_iter().zip(p) {
                ui.add(
                    egui::DragValue::new(value)
                        .custom_parser(parse_number)
                        .range(-2000.0..=2000.0)
                        .speed(0.2)
                        .fixed_decimals(1)
                        .prefix(axis),
                );
            }
        });
    };
    match origin {
        Origin::Point(p) => position(ui, "Position", p),
        Origin::Line { a, b, endless } => {
            position(ui, "De", a);
            position(ui, "À", b);
            ui.checkbox(endless, "Prolonger jusqu'aux bords");
        }
    }
}

/// Cadre d'un petit graphique. Renvoie sa zone et la réponse à la souris.
fn plot_frame(ui: &mut egui::Ui, sense: egui::Sense) -> (egui::Rect, egui::Response) {
    let size = egui::vec2(ui.available_width() - 4.0, 80.0);
    let (rect, response) = ui.allocate_exact_size(size, sense);
    ui.painter().rect(
        rect,
        3.0,
        ui.visuals().extreme_bg_color,
        ui.visuals().widgets.noninteractive.bg_stroke,
        egui::StrokeKind::Inside,
    );
    (rect.shrink(8.0), response)
}

/// Courbe de diffusion, du centre à gauche jusqu'au bord à droite. Tirer une
/// poignée la rend libre.
fn curve_plot(ui: &mut egui::Ui, curve: &mut Curve) {
    let (rect, response) = plot_frame(ui, egui::Sense::click_and_drag());
    let handles = curve.handles();
    // Une courbe libre peut passer sous zéro.
    let low = if handles.iter().any(|&v| v < 0.0) {
        -1.0
    } else {
        0.0
    };
    let to_screen = |d: f32, v: f32| {
        egui::pos2(
            rect.left() + d * rect.width(),
            rect.bottom() - (v - low) / (1.0 - low) * rect.height(),
        )
    };
    if response.dragged()
        && let Some(mouse) = response.interact_pointer_pos()
    {
        let id = response.id.with("poignée");
        let nearest = ((mouse.x - rect.left()) / rect.width() * 4.0).round();
        let nearest = nearest.clamp(0.0, 3.0) as usize;
        let index = if response.drag_started() {
            ui.data_mut(|d| d.insert_temp(id, nearest));
            nearest
        } else {
            ui.data(|d| d.get_temp(id)).unwrap_or(nearest)
        };
        let v = low + (rect.bottom() - mouse.y) / rect.height() * (1.0 - low);
        let mut handles = handles;
        // Tirer nettement sous le cadre ouvre la partie négative.
        handles[index] = if v < 0.0 && v > -0.15 {
            0.0
        } else {
            v.clamp(-1.0, 1.0)
        };
        *curve = Curve::Custom(handles);
    }
    let painter = ui.painter_at(rect.expand(8.0));
    let weak = Stroke::new(1.0, ui.visuals().weak_text_color());
    painter.line_segment([to_screen(0.0, 0.0), to_screen(1.0, 0.0)], weak);
    let line = (0..=80)
        .map(|i| i as f32 / 80.0)
        .map(|d| to_screen(d, curve.eval(d)))
        .collect();
    painter.line(line, Stroke::new(2.0, ACCENT));
    for (i, v) in curve.handles().into_iter().enumerate() {
        painter.circle_filled(to_screen(i as f32 * 0.25, v), 4.0, PLAIN);
    }
    response.on_hover_text(
        "Tirez un point pour dessiner votre courbe : centre à gauche, bord à droite",
    );
}

/// Profil de l'onde sur 20 cm.
fn wave_plot(ui: &mut egui::Ui, wave: &Wave) {
    const LENGTH_MM: f32 = 200.0;
    let (rect, response) = plot_frame(ui, egui::Sense::hover());
    let count = (rect.width() * 2.0) as usize;
    let values: Vec<f32> = (0..=count)
        .map(|i| wave.eval(i as f32 / count as f32 * LENGTH_MM))
        .collect();
    let peak = values.iter().fold(1e-3f32, |m, v| m.max(v.abs()));
    let line = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            egui::pos2(
                rect.left() + i as f32 / count as f32 * rect.width(),
                rect.center().y - v / peak * rect.height() * 0.5,
            )
        })
        .collect();
    let painter = ui.painter_at(rect.expand(8.0));
    let weak = Stroke::new(1.0, ui.visuals().weak_text_color());
    painter.line_segment([rect.left_center(), rect.right_center()], weak);
    painter.line(line, Stroke::new(1.5, ACCENT));
    response.on_hover_text("Profil de l'onde sur les 20 premiers centimètres");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_aligns_every_fifteen_degrees() {
        let from = Vec2::new(10.0, 10.0);
        let p = align(from, Vec2::new(60.0, 13.0));
        assert!((p - Vec2::new(60.0, 10.0)).length() < 1e-3);
        let p = align(from, Vec2::new(30.0, 29.0));
        assert!((p.x - p.y).abs() < 1e-3);
    }

    #[test]
    fn an_endless_line_is_cut_at_the_edges() {
        let size = Vec2::new(100.0, 50.0);
        let (a, b) = clip_line(Vec2::new(40.0, 20.0), Vec2::new(41.0, 21.0), size).unwrap();
        assert!((a - Vec2::new(20.0, 0.0)).length() < 1e-3);
        assert!((b - Vec2::new(70.0, 50.0)).length() < 1e-3);
        assert!(clip_line(Vec2::new(0.0, 60.0), Vec2::new(1.0, 60.0), size).is_none());
    }
}
