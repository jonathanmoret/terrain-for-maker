//! Mode « Points » : poser, déplacer et régler des points, des droites, des
//! courbes de Bézier et des ondes.

use super::{EditorApp, length_slider, number, parse_number, percent_slider};
use crate::bezier::{self, Bezier, Node, Path, Side, Sweep};
use crate::elements::{
    Bump, Combine, Curve, Effect, Element, Layer, MAX_HEIGHT_MM, MAX_RADIUS_MM, MAX_WAVELENGTH_MM,
    MIN_RADIUS_MM, MIN_WAVELENGTH_MM, Origin, Wave, WaveShape,
};
use eframe::egui::{self, Color32, RichText, Stroke};
use glam::Vec2;

/// Une droite plus courte est un clic sans glissement.
const SHORTEST_LINE_MM: f32 = 1.0;
/// Distance à la souris où un élément est attrapé, en points d'écran.
const GRAB: f32 = 10.0;
/// Un clic qui tremble moins que cela pose un angle, sans poignées.
const SHORTEST_HANDLE: f32 = 5.0;
const FULL: &str = "Le nombre maximal d'éléments est atteint.";

const ACCENT: Color32 = Color32::from_rgb(255, 170, 60);
const PLAIN: Color32 = Color32::from_rgb(240, 240, 240);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Handle {
    Whole,
    /// Une extrémité d'une droite.
    End(usize),
    /// Un point d'ancrage d'une courbe.
    Node(usize),
    /// Une poignée d'un point d'ancrage.
    Tip(usize, Side),
    /// Les deux poignées d'un point qui vient d'être posé.
    Pull(usize),
}

pub(super) struct Drag {
    /// Vide pour le premier point d'une courbe, qui n'est pas encore posée.
    index: Option<usize>,
    handle: Handle,
    last: Vec2,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Shape {
    #[default]
    Point,
    Line,
    Curve,
}

/// Tracé d'une courbe, point après point.
#[derive(Clone, Copy, Default)]
enum Pen {
    #[default]
    Up,
    /// Il faut un deuxième point pour que la courbe existe.
    Started(Node),
    /// Chaque clic prolonge l'élément choisi.
    Extending,
}

/// Touches enfoncées pendant un geste.
#[derive(Clone, Copy)]
struct Keys {
    /// Maj : tous les 15°.
    straight: bool,
    /// Alt : une poignée sans l'autre.
    free: bool,
}

impl Keys {
    fn new(m: egui::Modifiers) -> Self {
        Self {
            straight: m.shift,
            free: m.alt,
        }
    }
}

/// Outil de pose et sélection.
#[derive(Default)]
pub(super) struct Editor {
    selected: Option<usize>,
    /// Point d'ancrage choisi dans l'élément choisi.
    node: Option<usize>,
    drag: Option<Drag>,
    pen: Pen,
    /// Le bouton était déjà enfoncé à l'image précédente.
    pressed: bool,
    shape: Shape,
    add_wave: bool,
    /// Réglages du prochain élément posé.
    bump: Bump,
    wave: Wave,
}

impl Editor {
    /// Choisit un élément, ou aucun. Le geste et le tracé en cours s'arrêtent.
    pub fn select(&mut self, index: Option<usize>) {
        self.selected = index;
        self.node = None;
        self.stop();
    }

    /// Termine le geste et le tracé en cours. Une courbe d'un seul point
    /// disparaît.
    pub fn stop(&mut self) {
        self.drag = None;
        self.pen = Pen::Up;
    }

    /// Touche Entrée ou Échap. Renvoie `false` si rien n'était en cours.
    pub fn finish_curve(&mut self) -> bool {
        let drawing = self.is_drawing();
        self.stop();
        drawing
    }

    pub fn is_drawing(&self) -> bool {
        !matches!(self.pen, Pen::Up)
    }

    /// Oublie le premier point d'une courbe, qui n'est pas encore dans
    /// l'historique.
    pub fn undo_start(&mut self) -> bool {
        let started = matches!(self.pen, Pen::Started(_));
        if started {
            self.stop();
        }
        started
    }

    pub fn after_undo(&mut self, layer: &Layer) {
        self.drag = None;
        self.selected = self.selected.filter(|&i| i < layer.elements.len());
        let count = self
            .selected
            .map_or(0, |i| layer.elements[i].origin.node_count());
        self.node = self.node.filter(|&i| i < count);
        if count == 0 {
            self.pen = Pen::Up;
        }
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
        self.project.terrain.layer().elements.get(index).cloned()
    }

    fn edit_elements(&mut self, edit: impl FnOnce(&mut Layer)) {
        let dirty = self.project.terrain.edit_layer(edit);
        self.changed(dirty);
    }

    pub(super) fn remove_selected(&mut self) {
        let selected = self.elements.selected;
        self.elements.select(None);
        if let Some(index) = selected {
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

    /// Élément sous la souris. Les points et les poignées passent avant le corps
    /// des droites et des courbes.
    fn element_at(&self, view: egui::Rect, mouse: egui::Pos2) -> Option<(usize, Handle)> {
        let elements = &self.project.terrain.layer().elements;
        let mut best: Option<(f32, usize, Handle)> = None;
        let mut offer = |p: Vec2, index: usize, handle: Handle| {
            let distance = self
                .on_screen(view, p)
                .map_or(f32::INFINITY, |p| p.distance(mouse));
            if distance < GRAB && best.is_none_or(|b| distance < b.0) {
                best = Some((distance, index, handle));
            }
        };
        for (i, e) in elements.iter().enumerate() {
            match &e.origin {
                Origin::Point(p) => offer((*p).into(), i, Handle::Whole),
                Origin::Line { a, b, .. } => {
                    offer((*a).into(), i, Handle::End(0));
                    offer((*b).into(), i, Handle::End(1));
                }
                Origin::Bezier(b) => {
                    for (k, node) in b.nodes.iter().enumerate() {
                        offer(node.at(), i, Handle::Node(k));
                        if self.elements.selected == Some(i) {
                            for side in visible_handles(b, k) {
                                offer(node.tip(side), i, Handle::Tip(k, side));
                            }
                        }
                    }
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
        let (origin, latest, keys) = ui.input(|i| {
            let latest = i.pointer.interact_pos();
            (
                i.pointer.press_origin().or(latest),
                latest,
                Keys::new(i.modifiers),
            )
        });
        if started && let Some(mouse) = origin {
            self.end_stroke();
            if let Some(p) = self.plane_position(view, mouse) {
                self.press_element(view, mouse, p, keys);
            }
        }
        if self.elements.drag.is_some() {
            // Le panneau, déjà dessiné, montre ces changements à l'image suivante.
            ui.ctx().request_repaint();
        }
        // Le glissement continue hors de la vue, et jusqu'au relâchement.
        if let Some(mouse) = latest
            && let Some(p) = self.plane_position(view, mouse)
        {
            self.drag_element(view, mouse, p, keys);
        }
        if !primary {
            self.drop_element();
            if response.double_clicked()
                && let Some(mouse) = latest
            {
                self.insert_node(view, mouse);
            }
            if let Some(mouse) = response.hover_pos() {
                let icon = if self.elements.is_drawing() {
                    match self.curve_end(view, mouse) {
                        Some(_) => egui::CursorIcon::PointingHand,
                        None => egui::CursorIcon::Crosshair,
                    }
                } else if self.element_at(view, mouse).is_some() {
                    egui::CursorIcon::Grab
                } else {
                    egui::CursorIcon::Crosshair
                };
                ui.ctx().set_cursor_icon(icon);
            }
        }
    }

    fn drag_element(&mut self, view: egui::Rect, mouse: egui::Pos2, p: Vec2, keys: Keys) {
        let Some(drag) = &mut self.elements.drag else {
            return;
        };
        let (index, handle, by) = (drag.index, drag.handle, p - drag.last);
        drag.last = p;
        if by == Vec2::ZERO {
            return;
        }
        // Une poignée, mesurée depuis son point d'ancrage.
        let handle_from = |node: &Node| {
            let at = self.on_screen(view, node.at());
            if at.is_some_and(|at| at.distance(mouse) < SHORTEST_HANDLE) {
                Vec2::ZERO
            } else if keys.straight {
                align(node.at(), p) - node.at()
            } else {
                p - node.at()
            }
        };
        let Some(index) = index else {
            if let Pen::Started(mut node) = self.elements.pen {
                node.pull(handle_from(&node));
                self.elements.pen = Pen::Started(node);
            }
            return;
        };
        let Some(e) = self.project.terrain.layer().elements.get(index) else {
            return;
        };
        let mut origin = e.origin.clone();
        match (handle, &mut origin) {
            (Handle::End(end), Origin::Line { a, b, .. }) => {
                let (moved, fixed) = if end == 0 { (a, b) } else { (b, a) };
                let fixed = Vec2::from(*fixed);
                *moved = if keys.straight { align(fixed, p) } else { p }.into();
            }
            (Handle::Node(i), Origin::Bezier(b)) => {
                b.nodes[i].at = (b.nodes[i].at() + by).into();
            }
            (Handle::Tip(i, side), Origin::Bezier(b)) => {
                let value = handle_from(&b.nodes[i]);
                b.nodes[i].set_handle(side, value, keys.free);
            }
            (Handle::Pull(i), Origin::Bezier(b)) => {
                let value = handle_from(&b.nodes[i]);
                b.nodes[i].pull(value);
            }
            (_, origin) => origin.translate(by),
        }
        self.edit_elements(|l| l.elements[index].origin = origin);
    }

    fn press_element(&mut self, view: egui::Rect, mouse: egui::Pos2, p: Vec2, keys: Keys) {
        if self.elements.is_drawing() {
            self.extend_curve(view, mouse, p, keys);
            return;
        }
        if let Some((index, handle)) = self.element_at(view, mouse) {
            // Le point d'ancrage reste choisi quand sa courbe est déplacée.
            let node = match handle {
                Handle::Node(i) | Handle::Tip(i, _) => Some(i),
                _ => None,
            };
            self.elements.select(Some(index));
            self.elements.node = node;
            self.elements.drag = Some(Drag {
                index: Some(index),
                handle,
                last: p,
            });
            if let Some(e) = self.selected_element() {
                self.elements.remember(e.effect);
            }
            return;
        }
        let (origin, handle) = match self.elements.shape {
            Shape::Point => (Origin::Point(p.into()), Handle::Whole),
            Shape::Line => (Origin::line(p, p), Handle::End(1)),
            Shape::Curve => {
                self.elements.select(None);
                self.elements.pen = Pen::Started(Node::corner(p));
                self.elements.drag = Some(Drag {
                    index: None,
                    handle: Handle::Pull(0),
                    last: p,
                });
                return;
            }
        };
        self.add_element(origin, handle, p);
    }

    /// Ajoute un élément et commence à le déplacer.
    fn add_element(&mut self, origin: Origin, handle: Handle, p: Vec2) -> bool {
        let layer = self.project.terrain.layer();
        let index = layer.elements.len();
        if !layer.has_room(1, origin.node_count()) {
            self.status = FULL.into();
            return false;
        }
        let effect = self.elements.effect();
        self.edit_elements(|l| l.elements.push(Element { origin, effect }));
        self.elements.select(Some(index));
        self.elements.drag = Some(Drag {
            index: Some(index),
            handle,
            last: p,
        });
        true
    }

    // --- Tracé d'une courbe -----------------------------------------------

    /// Courbe en cours de tracé, avec son numéro.
    fn drawn_curve(&self) -> Option<(usize, &Bezier)> {
        let index = self.elements.selected?;
        match (
            self.elements.pen,
            &self.project.terrain.layer().elements.get(index)?.origin,
        ) {
            (Pen::Extending, Origin::Bezier(b)) => Some((index, b)),
            _ => None,
        }
    }

    /// Un clic à cet endroit termine le tracé : sur le premier point, en
    /// fermant la courbe, ce que dit la réponse, ou sur le dernier.
    fn curve_end(&self, view: egui::Rect, mouse: egui::Pos2) -> Option<bool> {
        let (_, curve) = self.drawn_curve()?;
        let distance = |node: &Node| {
            self.on_screen(view, node.at())
                .map_or(f32::INFINITY, |p| p.distance(mouse))
        };
        let (first, last) = (
            distance(curve.nodes.first()?),
            distance(curve.nodes.last()?),
        );
        (first.min(last) < GRAB).then_some(first < last)
    }

    fn extend_curve(&mut self, view: egui::Rect, mouse: egui::Pos2, p: Vec2, keys: Keys) {
        let place = |from: &Node| {
            Node::corner(if keys.straight {
                align(from.at(), p)
            } else {
                p
            })
        };
        if let Pen::Started(first) = self.elements.pen {
            let at = self.on_screen(view, first.at());
            // Un double clic ne pose pas deux points au même endroit.
            if at.is_some_and(|at| at.distance(mouse) < GRAB) {
                return;
            }
            let curve = Bezier {
                nodes: vec![first, place(&first)],
                closed: false,
            };
            if self.add_element(Origin::Bezier(curve), Handle::Pull(1), p) {
                self.elements.pen = Pen::Extending;
                self.elements.node = Some(1);
            }
            return;
        }
        let end = self.curve_end(view, mouse);
        let Some((index, curve)) = self.drawn_curve() else {
            self.elements.stop();
            return;
        };
        if let Some(close) = end {
            self.elements.stop();
            if close {
                self.edit_elements(|l| {
                    if let Origin::Bezier(b) = &mut l.elements[index].origin {
                        b.closed = true;
                    }
                });
            }
            return;
        }
        let count = curve.nodes.len();
        let node = place(&curve.nodes[count - 1]);
        if !self.project.terrain.layer().has_room(0, 1) {
            self.status = FULL.into();
            return;
        }
        self.edit_elements(|l| {
            if let Origin::Bezier(b) = &mut l.elements[index].origin {
                b.nodes.push(node);
            }
        });
        self.elements.node = Some(count);
        self.elements.drag = Some(Drag {
            index: Some(index),
            handle: Handle::Pull(count),
            last: p,
        });
    }

    /// Double clic sur une courbe : ajoute un point d'ancrage à cet endroit.
    fn insert_node(&mut self, view: egui::Rect, mouse: egui::Pos2) {
        if self.elements.is_drawing() {
            return;
        }
        let Some((index, Handle::Whole)) = self.element_at(view, mouse) else {
            return;
        };
        let Some(p) = self.plane_position(view, mouse) else {
            return;
        };
        let layer = self.project.terrain.layer();
        let Origin::Bezier(curve) = &layer.elements[index].origin else {
            return;
        };
        if !layer.has_room(0, 1) {
            self.status = FULL.into();
            return;
        }
        let Some(place) = Path::new(curve).nearest(p, f32::INFINITY) else {
            return;
        };
        let mut curve = curve.clone();
        let node = curve.insert(place);
        self.edit_elements(|l| l.elements[index].origin = Origin::Bezier(curve));
        self.end_stroke();
        self.elements.select(Some(index));
        self.elements.node = Some(node);
    }

    fn drop_element(&mut self) {
        let Some(drag) = self.elements.drag.take() else {
            return;
        };
        let elements = &self.project.terrain.layer().elements;
        let Some((index, e)) = drag.index.and_then(|i| Some((i, elements.get(i)?))) else {
            return;
        };
        let too_short = match e.origin {
            Origin::Line { a, b, .. } => Vec2::from(a).distance(b.into()) < SHORTEST_LINE_MM,
            _ => false,
        };
        if too_short {
            self.elements.select(None);
            self.edit_elements(|l| {
                l.elements.remove(index);
            });
            self.status = "Glissez la souris pour tracer une droite.".into();
        }
        self.end_stroke();
    }

    // --- Dessin ---------------------------------------------------------

    /// Points à relier pour dessiner une courbe, ou une droite prolongée si
    /// besoin jusqu'aux bords du terrain. Vide pour un point.
    fn line_path(&self, origin: &Origin) -> Vec<Vec2> {
        match *origin {
            Origin::Point(_) => Vec::new(),
            Origin::Bezier(ref b) => b.flatten(),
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
                for path in self.outline(e, reach) {
                    self.draw_path(painter, view, &path, stroke);
                }
            }
            let path = self.line_path(&e.origin);
            // Un liseré sombre reste lisible sur les couleurs claires.
            let shade = Stroke::new(width + 2.0, Color32::from_black_alpha(120));
            self.draw_path(painter, view, &path, shade);
            self.draw_path(painter, view, &path, Stroke::new(width, color));
            let (anchors, radius) = match &e.origin {
                Origin::Point(p) => (vec![Vec2::from(*p)], 6.0),
                Origin::Line { a, b, .. } => (vec![Vec2::from(*a), Vec2::from(*b)], 6.0),
                Origin::Bezier(b) => {
                    if selected {
                        for (k, node) in b.nodes.iter().enumerate() {
                            self.draw_handles(painter, view, node, visible_handles(b, k));
                        }
                        // La poignée du dernier point guide la suite du tracé.
                        if matches!(self.elements.pen, Pen::Extending)
                            && let Some(last) = b.nodes.last()
                        {
                            self.draw_handles(painter, view, last, pulled_handles(last));
                        }
                    }
                    let radius = if selected { 5.0 } else { 4.0 };
                    (b.nodes.iter().map(Node::at).collect(), radius)
                }
            };
            for (k, p) in anchors.into_iter().enumerate() {
                let Some(p) = self.on_screen(view, p) else {
                    continue;
                };
                let chosen = selected && self.elements.node == Some(k);
                let fill = if chosen { Color32::WHITE } else { color };
                painter.circle(p, radius, fill, Stroke::new(1.5, Color32::BLACK));
                // Une courbe a trop de points pour les entourer tous.
                let ringed = k == 0 || !matches!(e.origin, Origin::Bezier(_));
                if ringed && matches!(e.effect, Effect::Wave(_)) {
                    painter.circle_stroke(p, radius + 4.0, Stroke::new(1.5, color));
                }
            }
        }
        self.draw_pen(painter, view);
    }

    fn draw_handles(
        &self,
        painter: &egui::Painter,
        view: egui::Rect,
        node: &Node,
        sides: impl Iterator<Item = Side>,
    ) {
        for side in sides {
            let line = [node.at(), node.tip(side)];
            self.draw_path(painter, view, &line, Stroke::new(1.0, PLAIN));
            if let Some(p) = self.on_screen(view, node.tip(side)) {
                painter.circle(p, 4.0, PLAIN, Stroke::new(1.0, Color32::BLACK));
            }
        }
    }

    /// Suite du tracé en cours, du dernier point jusqu'à la souris.
    fn draw_pen(&self, painter: &egui::Painter, view: egui::Rect) {
        let last = match (self.elements.pen, self.drawn_curve()) {
            (Pen::Started(first), _) => first,
            (_, Some((_, curve))) => curve.nodes[curve.nodes.len() - 1],
            _ => return,
        };
        let (mouse, keys) = painter
            .ctx()
            .input(|i| (i.pointer.hover_pos(), Keys::new(i.modifiers)));
        if self.elements.drag.is_none()
            && let Some(mouse) = mouse.filter(|&m| view.contains(m))
            && let Some(p) = self.plane_position(view, mouse)
        {
            let next = match self.curve_end(view, mouse) {
                Some(true) => self.drawn_curve().map(|(_, curve)| curve.nodes[0]),
                Some(false) => None,
                None if keys.straight => Some(Node::corner(align(last.at(), p))),
                None => Some(Node::corner(p)),
            };
            if let Some(next) = next {
                let path: Vec<Vec2> = bezier::flatten(bezier::cubic(&last, &next)).collect();
                let stroke = Stroke::new(1.5, ACCENT.gamma_multiply(0.7));
                self.draw_path(painter, view, &path, stroke);
            }
        }
        if let Pen::Started(node) = self.elements.pen {
            self.draw_handles(painter, view, &node, pulled_handles(&node));
            if let Some(p) = self.on_screen(view, node.at()) {
                painter.circle(p, 5.0, Color32::WHITE, Stroke::new(1.5, Color32::BLACK));
            }
        }
    }

    /// Limite de diffusion autour d'un élément.
    fn outline(&self, e: &Element, reach: f32) -> Vec<Vec<Vec2>> {
        let origin = &e.origin;
        let (a, b) = match origin {
            Origin::Point(a) => (Vec2::from(*a), Vec2::from(*a)),
            Origin::Line { a, b, .. } => (Vec2::from(*a), Vec2::from(*b)),
            Origin::Bezier(b) => {
                let sweep = Sweep::new(b).filter(|_| e.sweeps());
                return match sweep {
                    Some(sweep) => sweep.outline(reach),
                    None => Path::new(b).outline(reach),
                };
            }
        };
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
            for (shape, name, hint) in [
                (Shape::Point, "Point", "Un seul endroit"),
                (Shape::Line, "Droite", "Entre deux points"),
                (
                    Shape::Curve,
                    "Courbe",
                    "Courbe de Bézier, avec autant de points que voulu",
                ),
            ] {
                picked |= ui
                    .selectable_value(&mut editor.shape, shape, name)
                    .on_hover_text(hint)
                    .clicked();
            }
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
            editor.select(None);
        }
        let drawing = editor.is_drawing();
        let hint = match editor.shape {
            _ if drawing => {
                "Cliquez pour ajouter un point, ou glissez pour arrondir. Un clic sur le premier point ferme la courbe."
            }
            Shape::Point => "Cliquez sur le plan pour poser un point.",
            Shape::Line => "Glissez sur le plan pour tracer une droite.",
            Shape::Curve => "Cliquez sur le plan pour commencer, ou glissez pour arrondir.",
        };
        ui.label(RichText::new(hint).weak());
        if drawing
            && ui
                .button("Terminer la courbe")
                .on_hover_text("Touche Entrée")
                .clicked()
        {
            editor.finish_curve();
        }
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
                let mut e = before.clone();
                effect_editor(ui, &mut e.effect);
                origin_editor(ui, &mut e.origin, &mut self.elements.node);
                if e != before && e.is_valid() {
                    self.elements.remember(e.effect);
                    if matches!(&e.origin, Origin::Bezier(b) if b.closed) {
                        // Une courbe fermée n'a plus de bout à prolonger.
                        self.elements.stop();
                    }
                    self.edit_elements(|l| l.elements[index] = e.clone());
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
                        self.duplicate(e);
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

    fn duplicate(&mut self, mut e: Element) {
        self.end_stroke();
        let layer = self.project.terrain.layer();
        let index = layer.elements.len();
        if !layer.has_room(1, e.origin.node_count()) {
            self.status = FULL.into();
            return;
        }
        e.origin.translate(Vec2::splat(10.0));
        self.edit_elements(|l| l.elements.push(e));
        self.elements.select(Some(index));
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
            self.elements.select(choice);
        }
    }
}

fn title(index: usize, e: &Element) -> String {
    let shape = match e.origin {
        Origin::Point(_) => "Point",
        Origin::Line { .. } => "Droite",
        Origin::Bezier(_) => "Courbe",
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

/// Poignées tirées hors de leur point d'ancrage.
fn pulled_handles(node: &Node) -> impl Iterator<Item = Side> {
    [Side::Before, Side::After]
        .into_iter()
        .filter(|&s| node.handle(s) != Vec2::ZERO)
}

/// Poignées à montrer pour un point d'ancrage : celles qui agissent.
fn visible_handles(curve: &Bezier, i: usize) -> impl Iterator<Item = Side> {
    pulled_handles(&curve.nodes[i]).filter(move |&s| curve.uses(i, s))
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
                .on_hover_text("De chaque côté pour une droite ou une courbe. Ctrl + molette");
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

fn origin_editor(ui: &mut egui::Ui, origin: &mut Origin, node: &mut Option<usize>) {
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
        Origin::Bezier(curve) => {
            ui.checkbox(&mut curve.closed, "Fermer la courbe");
            if ui
                .button("Arrondir toute la courbe")
                .on_hover_text("Oriente les poignées de tous les points d'après leurs voisins")
                .clicked()
            {
                curve.smooth_all();
            }
            let count = curve.nodes.len();
            let Some(i) = node.filter(|&i| i < count) else {
                let hint = "Cliquez sur un point de la courbe pour le régler. Un double clic sur la courbe en ajoute un.";
                ui.label(RichText::new(hint).weak());
                return;
            };
            position(ui, &format!("Point {}", i + 1), &mut curve.nodes[i].at);
            ui.horizontal(|ui| {
                if ui
                    .button("Arrondir")
                    .on_hover_text("Tirez ensuite les poignées. Alt en déplace une seule")
                    .clicked()
                {
                    curve.smooth(i);
                }
                if ui
                    .button("Angle")
                    .on_hover_text("Retire les poignées de ce point")
                    .clicked()
                {
                    curve.nodes[i] = Node::corner(curve.nodes[i].at());
                }
                if ui
                    .add_enabled(count > 2, egui::Button::new("Retirer"))
                    .on_hover_text("Retire ce point de la courbe")
                    .on_disabled_hover_text("Une courbe garde au moins deux points.")
                    .clicked()
                {
                    curve.nodes.remove(i);
                    *node = None;
                }
            });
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
