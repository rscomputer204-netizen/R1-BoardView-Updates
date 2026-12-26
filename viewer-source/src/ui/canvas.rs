//! Port of `app/ui/canvas.py` (BoardCanvas): same transform, colours,
//! zoom limits, selection rules, connection wiring and context menu.
use super::theme::{pt, regular, semibold};
use boardviewer::document::{Document, PinGrid};
use boardviewer::models::{Layer, Part, PinId};
use eframe::egui::{
    self, Align2, Color32, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
    epaint::Mesh, pos2, vec2,
};
use std::collections::{HashMap, HashSet};

const BG: Color32 = Color32::BLACK;
const PART_NORMAL: Color32 = Color32::from_rgb(115, 115, 115);
const PART_SELECTED: Color32 = Color32::from_rgb(240, 20, 20);
const PART_CONNECTED: Color32 = Color32::from_rgb(230, 235, 10);
const PIN_BORDER: Color32 = Color32::from_rgb(200, 205, 210);
const PIN_SELECTED: Color32 = Color32::from_rgb(240, 20, 20);
const PIN_NET: Color32 = Color32::from_rgb(230, 235, 10);
const VIA: Color32 = Color32::from_rgba_premultiplied(0, 124, 136, 210);
const VIA_NET: Color32 = Color32::from_rgb(230, 235, 10);
const CROSSHAIR: Color32 = Color32::from_rgba_premultiplied(164, 21, 70, 180);
const WIRE_SAME: Color32 = Color32::from_rgba_premultiplied(11, 193, 198, 200);
const WIRE_CROSS: Color32 = Color32::from_rgba_premultiplied(200, 110, 0, 200);
const DEST_PART: Color32 = Color32::from_rgb(50, 255, 130);
const MAX_WIRES: usize = 400;
const WORLD_PIN_RADIUS: f64 = 5.5;
/// Below this on-screen radius a pad is drawn as a faint dot instead of a ring.
const DOT_RADIUS: f32 = 1.2;
/// "Find in Parts": the part's larger side fills this share of the view's smaller side.
const FOCUS_FILL: f64 = 0.33;

/// Signals emitted by the canvas (`pin_selected`, `part_selected`, …).
#[derive(Debug, Clone, PartialEq)]
pub enum CanvasEvent {
    PinSelected(Option<PinId>),
    PartSelected(Option<String>),
    NetSelected(String),
    Hover(String),
    LayerChanged(Layer),
    ZoomChanged,
    /// "Find in Schematic" on a part (or a pin of it): search the PDF for its name.
    FindInSchematic(String),
}

#[derive(Debug, Clone)]
struct Wire {
    from: (f64, f64),
    to: (f64, f64),
    same: bool,
    destination_top: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum MenuTarget {
    Pin(PinId),
    Part(String),
    Nothing,
}

#[derive(Debug)]
pub struct BoardCanvas {
    pub current_layer: Layer,
    pub zoom: f64,
    pan_x: f64,
    pan_y: f64,
    rotation_deg: i32,
    pub flip_h: bool,
    pub flip_v: bool,
    pub selected_part: Option<String>,
    pub selected_pin: Option<PinId>,
    pub selected_net: String,
    highlight_net_parts: HashSet<String>,
    pub show_outline: bool,
    pub show_pins: bool,
    pub show_test_points: bool,
    show_labels: bool,
    show_crosshair: bool,
    wires: Vec<Wire>,
    pin_wire_type: HashMap<PinId, (bool, bool)>,
    destination_parts: HashSet<String>,
    ratsnest_active: bool,
    ratsnest_truncated: bool,
    ratsnest_total: usize,
    wire_show_top: bool,
    wire_show_bot: bool,
    dragging: bool,
    size: Vec2,
    initial_fit_done: bool,
    menu_target: MenuTarget,
    /// Whether this board has a schematic PDF open (enables "Find in Schematic").
    pub schematic_loaded: bool,
    /// Options → Mouse: drag (pan) and wheel-zoom speed multipliers.
    pub drag_speed: f64,
    pub zoom_speed: f64,
    events: Vec<CanvasEvent>,
}

impl BoardCanvas {
    pub fn new() -> Self {
        Self {
            current_layer: Layer::Top,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            rotation_deg: 0,
            flip_h: false,
            flip_v: false,
            selected_part: None,
            selected_pin: None,
            selected_net: String::new(),
            highlight_net_parts: HashSet::new(),
            show_outline: true,
            show_pins: true,
            show_test_points: false,
            show_labels: true,
            show_crosshair: true,
            wires: Vec::new(),
            pin_wire_type: HashMap::new(),
            destination_parts: HashSet::new(),
            ratsnest_active: false,
            ratsnest_truncated: false,
            ratsnest_total: 0,
            wire_show_top: true,
            wire_show_bot: true,
            dragging: false,
            size: Vec2::ZERO,
            initial_fit_done: false,
            menu_target: MenuTarget::Nothing,
            schematic_loaded: false,
            drag_speed: 1.0,
            zoom_speed: 1.0,
            events: Vec::new(),
        }
    }

    pub fn take_events(&mut self) -> Vec<CanvasEvent> {
        std::mem::take(&mut self.events)
    }

    fn emit(&mut self, event: CanvasEvent) {
        self.events.push(event);
    }

    // === View commands ===

    pub fn set_layer(&mut self, layer: Layer) {
        if self.current_layer != layer {
            self.current_layer = layer;
            self.emit(CanvasEvent::LayerChanged(layer));
        }
    }

    pub fn flip_layer(&mut self) {
        self.set_layer(if self.current_layer == Layer::Top {
            Layer::Bottom
        } else {
            Layer::Top
        });
    }

    pub fn flip_horizontal(&mut self) {
        self.flip_h = !self.flip_h;
    }

    pub fn flip_vertical(&mut self) {
        self.flip_v = !self.flip_v;
    }

    pub fn rotate_cw(&mut self) {
        self.rotation_deg = (self.rotation_deg + 90) % 360;
    }

    pub fn rotate_ccw(&mut self) {
        self.rotation_deg = (self.rotation_deg - 90 + 360) % 360;
    }

    pub fn set_wire_layer_filter(&mut self, show_top: bool, show_bot: bool) {
        self.wire_show_top = show_top;
        self.wire_show_bot = show_bot;
    }

    pub fn zoom_in(&mut self, doc: &Document) {
        self.zoom_at_pos(doc, 1.6, self.center());
    }

    pub fn zoom_out(&mut self, doc: &Document) {
        self.zoom_at_pos(doc, 0.625, self.center());
    }

    fn center(&self) -> (f64, f64) {
        (f64::from(self.size.x) / 2.0, f64::from(self.size.y) / 2.0)
    }

    pub fn fit_zoom(&self, doc: &Document) -> f64 {
        let b = &doc.board;
        let w = f64::from(self.size.x).max(100.0);
        let h = f64::from(self.size.y).max(100.0);
        let bw = (b.max_x - b.min_x).max(10.0);
        let bh = (b.max_y - b.min_y).max(10.0);
        ((w * 0.90) / bw).min((h * 0.90) / bh).max(0.001)
    }

    fn zoom_at_pos(&mut self, doc: &Document, factor: f64, (sx, sy): (f64, f64)) {
        let (min_zoom, max_zoom) = self.zoom_limits(doc);
        let new_zoom = (self.zoom * factor).min(max_zoom).max(min_zoom);
        if (new_zoom - self.zoom).abs() < 1e-9 {
            return;
        }
        let ax = (sx - self.pan_x) / self.zoom;
        let ay = (sy - self.pan_y) / self.zoom;
        self.zoom = new_zoom;
        self.pan_x = sx - ax * self.zoom;
        self.pan_y = sy - ay * self.zoom;
        self.emit(CanvasEvent::ZoomChanged);
    }

    /// Allowed zoom range for this board (same limits as the wheel).
    fn zoom_limits(&self, doc: &Document) -> (f64, f64) {
        let fit = self.fit_zoom(doc);
        ((fit * 0.85).max(0.001), (fit * 220.0).clamp(20.0, 35.0))
    }

    /// Zoom as a percentage of "fit the whole board" (100 %).
    pub fn zoom_percent(&self, doc: &Document) -> f64 {
        (self.zoom / self.fit_zoom(doc) * 100.0).round()
    }

    /// Zoom in on a part so it fills about a third of the view, centred.
    pub fn focus_part(&mut self, doc: &Document, name: &str) {
        let Some(part) = doc.board.parts.get(name) else {
            return;
        };
        let (min_x, min_y, max_x, max_y) = if part.has_bbox() {
            (part.min_x, part.min_y, part.max_x, part.max_y)
        } else {
            let pins: Vec<&boardviewer::models::Pin> =
                part.pins.iter().map(|&id| &doc.board.pins[id]).collect();
            if pins.is_empty() {
                let (x, y) = part_anchor(part);
                (x - 10.0, y - 10.0, x + 10.0, y + 10.0)
            } else {
                pins.iter().fold(
                    (
                        f64::INFINITY,
                        f64::INFINITY,
                        f64::NEG_INFINITY,
                        f64::NEG_INFINITY,
                    ),
                    |(a, b, c, d), p| (a.min(p.x), b.min(p.y), c.max(p.x), d.max(p.y)),
                )
            }
        };
        let extent = (max_x - min_x).max(max_y - min_y).max(10.0);
        let view = if self.size.x > 10.0 && self.size.y > 10.0 {
            f64::from(self.size.x.min(self.size.y))
        } else {
            600.0
        };
        // Never further out than the whole board, never past the zoom limit.
        let (_, high) = self.zoom_limits(doc);
        let low = self.fit_zoom(doc).min(high);
        self.zoom = (view * FOCUS_FILL / extent).clamp(low, high);
        self.center_on_world(doc, (min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
        self.emit(CanvasEvent::ZoomChanged);
    }

    pub fn zoom_to_fit(&mut self, doc: &Document) {
        if self.size.x <= 10.0 || self.size.y <= 10.0 {
            return;
        }
        let b = &doc.board;
        self.zoom = self.fit_zoom(doc);
        let (bcx, bcy) = ((b.min_x + b.max_x) / 2.0, (b.min_y + b.max_y) / 2.0);
        self.pan_x = f64::from(self.size.x) / 2.0 - bcx * self.zoom;
        self.pan_y = f64::from(self.size.y) / 2.0 - bcy * self.zoom;
        self.emit(CanvasEvent::ZoomChanged);
    }

    // === Transform (identical to world_to_screen / screen_to_world) ===

    fn frame(&self, doc: &Document) -> Transform {
        let b = &doc.board;
        let radians = f64::from(self.rotation_deg).to_radians();
        Transform {
            bcx: (b.min_x + b.max_x) / 2.0,
            bcy: (b.min_y + b.max_y) / 2.0,
            flip_h: (self.current_layer == Layer::Bottom) ^ self.flip_h,
            flip_v: self.flip_v,
            rotated: self.rotation_deg != 0,
            cos: if self.rotation_deg != 0 {
                radians.cos()
            } else {
                1.0
            },
            sin: if self.rotation_deg != 0 {
                radians.sin()
            } else {
                0.0
            },
            zoom: self.zoom,
            pan_x: self.pan_x,
            pan_y: self.pan_y,
        }
    }

    pub fn center_on_world(&mut self, doc: &Document, x: f64, y: f64) {
        let (sx, sy) = self.frame(doc).to_screen(x, y);
        self.pan_x += f64::from(self.size.x) / 2.0 - sx;
        self.pan_y += f64::from(self.size.y) / 2.0 - sy;
    }

    // === Selection ===

    fn clear_wires(&mut self) {
        self.wires.clear();
        self.pin_wire_type.clear();
        self.destination_parts.clear();
        self.ratsnest_active = false;
        self.ratsnest_truncated = false;
        self.ratsnest_total = 0;
    }

    pub fn select_part_by_name(&mut self, doc: &Document, refdes: &str, center: bool) {
        let Some(part) = doc.board.parts.get(refdes) else {
            return;
        };
        self.selected_part = Some(refdes.to_owned());
        self.selected_pin = None;
        self.selected_net.clear();
        self.highlight_net_parts.clear();
        self.clear_wires();
        if matches!(part.layer, Layer::Top | Layer::Bottom) && part.layer != self.current_layer {
            self.set_layer(part.layer);
        }
        if center {
            let (x, y) = part_anchor(part);
            self.center_on_world(doc, x, y);
        }
        self.emit(CanvasEvent::PartSelected(Some(refdes.to_owned())));
    }

    pub fn select_net_by_name(&mut self, doc: &Document, net_name: &str, center: bool) {
        let Some(net) = doc.board.nets.get(net_name) else {
            return;
        };
        self.selected_net = net_name.to_owned();
        self.highlight_net_parts = net
            .pins
            .iter()
            .map(|&id| &doc.board.pins[id].part_name)
            .filter(|name| !name.is_empty() && self.selected_part.as_ref() != Some(*name))
            .cloned()
            .collect();
        if center && let Some(&first) = net.pins.first() {
            let pin = &doc.board.pins[first];
            self.center_on_world(doc, pin.x, pin.y);
        }
        self.emit(CanvasEvent::NetSelected(net_name.to_owned()));
    }

    pub fn select_pin(&mut self, doc: &Document, id: PinId, center: bool) {
        let pin = &doc.board.pins[id];
        self.selected_pin = Some(id);
        self.selected_part = (!pin.part_name.is_empty()
            && doc.board.parts.contains_key(&pin.part_name))
        .then(|| pin.part_name.clone());
        self.clear_wires();
        if pin.net_name.is_empty() {
            self.selected_net.clear();
            self.highlight_net_parts.clear();
        } else {
            let net = pin.net_name.clone();
            self.select_net_by_name(doc, &net, false);
        }
        if center {
            self.center_on_world(doc, pin.x, pin.y);
        }
        self.emit(CanvasEvent::PinSelected(Some(id)));
    }

    #[cfg(test)]
    pub fn wiring_shown(&self) -> bool {
        self.ratsnest_active || !self.wires.is_empty()
    }

    /// Clear the selection, net highlight and wiring; zoom, position and side stay.
    pub fn reset_selection(&mut self) {
        self.deselect_all();
    }

    fn deselect_all(&mut self) {
        let changed = self.selected_pin.is_some()
            || self.selected_part.is_some()
            || !self.selected_net.is_empty();
        self.selected_pin = None;
        self.selected_part = None;
        self.selected_net.clear();
        self.highlight_net_parts.clear();
        self.clear_wires();
        if changed {
            self.emit(CanvasEvent::PinSelected(None));
            self.emit(CanvasEvent::PartSelected(None));
        }
    }

    // === Connection wiring ===

    fn build_ratsnest(&mut self, doc: &Document, sources: &[PinId], exclude_part: Option<&str>) {
        self.clear_wires();
        let board = &doc.board;
        for &source in sources {
            let src = &board.pins[source];
            let Some(net) = board
                .nets
                .get(&src.net_name)
                .filter(|_| !src.net_name.is_empty())
            else {
                continue;
            };
            if net.is_ground {
                continue;
            }
            for &target in &net.pins {
                let dst = &board.pins[target];
                if target == source || exclude_part.is_some_and(|p| dst.part_name == p) {
                    continue;
                }
                if dst.part_name.is_empty() || doc.tp_names.contains(&dst.part_name) {
                    continue;
                }
                self.ratsnest_total += 1;
                if self.wires.len() >= MAX_WIRES {
                    self.ratsnest_truncated = true;
                    continue;
                }
                let same = src.layer == dst.layer;
                self.wires.push(Wire {
                    from: (src.x, src.y),
                    to: (dst.x, dst.y),
                    same,
                    destination_top: dst.layer == Layer::Top,
                });
                self.destination_parts.insert(dst.part_name.clone());
                for id in [source, target] {
                    let entry = self.pin_wire_type.entry(id).or_default();
                    if same { entry.0 = true } else { entry.1 = true }
                }
            }
        }
        self.ratsnest_active = !self.wires.is_empty();
    }

    fn show_wiring_for_pin(&mut self, doc: &Document, id: PinId) {
        if self.selected_pin != Some(id) {
            self.select_pin(doc, id, false);
        }
        self.build_ratsnest(doc, &[id], None);
    }

    pub fn show_wiring_for_part(&mut self, doc: &Document, name: &str) {
        if self.selected_part.as_deref() != Some(name) {
            self.select_part_by_name(doc, name, false);
        }
        let pins = doc.board.parts[name].pins.clone();
        self.build_ratsnest(doc, &pins, Some(name));
    }

    // === Hit testing ===

    fn find_pin_at(&self, doc: &Document, (sx, sy): (f64, f64)) -> Option<PinId> {
        let (wx, wy) = self.frame(doc).to_world(sx, sy);
        let radius = (15.0 / self.zoom).max(6.0);
        let mut best = None;
        let mut best_distance = radius * radius;
        let grid = doc.grid(self.current_layer);
        let (gx, gy) = (PinGrid::cell(wx), PinGrid::cell(wy));
        for dx in -1..=1 {
            for dy in -1..=1 {
                for &id in grid.get(gx + dx, gy + dy) {
                    let pin = &doc.board.pins[id];
                    let distance = (pin.x - wx).powi(2) + (pin.y - wy).powi(2);
                    if distance <= best_distance {
                        best_distance = distance;
                        best = Some(id);
                    }
                }
            }
        }
        best
    }

    fn find_part_at<'a>(&self, doc: &'a Document, (sx, sy): (f64, f64)) -> Option<&'a Part> {
        let (wx, wy) = self.frame(doc).to_world(sx, sy);
        // Pick the same box that is drawn. For genuine nested footprints the
        // smaller visible body wins; an enclosing connector must not swallow it.
        let area = |p: &Part| (p.max_x - p.min_x) * (p.max_y - p.min_y);
        doc.board
            .parts
            .values()
            .filter(|p| {
                p.layer == self.current_layer
                    && p.has_bbox()
                    && p.min_x <= wx
                    && wx <= p.max_x
                    && p.min_y <= wy
                    && wy <= p.max_y
            })
            .min_by(|a, b| area(a).total_cmp(&area(b)))
    }

    pub fn hover_text(doc: &Document, id: PinId) -> String {
        let pin = &doc.board.pins[id];
        format!(
            "{}.{} | Net: {} ({})",
            pin.part_name,
            pin.pin_number,
            pin.net_name,
            pin.layer.name()
        )
    }

    /// Left button pressed at `pos`: select the pin or part there (if any) and
    /// start panning, so the board moves from wherever the drag begins.
    fn press_primary(&mut self, doc: &Document, pos: (f64, f64)) {
        if let Some(id) = self.find_pin_at(doc, pos) {
            self.select_pin(doc, id, false);
        } else if let Some(name) = self.find_part_at(doc, pos).map(|p| p.name.clone()) {
            self.select_part_by_name(doc, &name, false);
        }
        self.dragging = true;
    }

    /// Left click without dragging: clicking empty board clears the selection
    /// (a pan that starts on empty board keeps it).
    fn click_primary(&mut self, doc: &Document, pos: (f64, f64)) {
        if self.find_pin_at(doc, pos).is_none() && self.find_part_at(doc, pos).is_none() {
            self.deselect_all();
        }
    }

    fn pan_by(&mut self, delta: Vec2) {
        self.pan_x += f64::from(delta.x) * self.drag_speed;
        self.pan_y += f64::from(delta.y) * self.drag_speed;
    }

    // === Widget ===

    pub fn show(&mut self, ui: &mut egui::Ui, doc: &Document) {
        let rect = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        self.handle_resize(doc, rect.size());
        let local = |p: Pos2| (f64::from(p.x - rect.min.x), f64::from(p.y - rect.min.y));
        let pointer = response.hover_pos().map(local);
        let (pressed, released, delta, wheel) = ui.input(|i| {
            let wheel: Vec<f64> = i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::MouseWheel { unit, delta, .. } => Some(match unit {
                        egui::MouseWheelUnit::Point => 1.0 + f64::from(delta.y) * 0.016,
                        egui::MouseWheelUnit::Line => 1.30_f64.powf(f64::from(delta.y)),
                        egui::MouseWheelUnit::Page => 1.30_f64.powf(f64::from(delta.y) * 3.0),
                    }),
                    _ => None,
                })
                .collect();
            let pressed = [
                egui::PointerButton::Primary,
                egui::PointerButton::Middle,
                egui::PointerButton::Secondary,
            ]
            .map(|b| i.pointer.button_pressed(b));
            let released = i.pointer.button_released(egui::PointerButton::Primary)
                || i.pointer.button_released(egui::PointerButton::Middle);
            (pressed, released, i.pointer.delta(), wheel)
        });
        if let Some(pos) = pointer {
            if pressed[0] && rect.width() >= 10.0 {
                // Pressing anywhere — pin, part or empty board — selects what is
                // under the cursor and starts panning from that point.
                self.press_primary(doc, pos);
            } else if pressed[1] {
                self.dragging = true;
            } else if pressed[2] {
                self.menu_target = match self.find_pin_at(doc, pos) {
                    Some(id) => MenuTarget::Pin(id),
                    None => self
                        .find_part_at(doc, pos)
                        .map_or(MenuTarget::Nothing, |p| MenuTarget::Part(p.name.clone())),
                };
            }
            for factor in wheel {
                // Options → Mouse: a faster zoom raises each notch's factor to a power.
                let factor = factor.max(0.01).powf(self.zoom_speed);
                self.zoom_at_pos(doc, factor.clamp(0.4, 2.5), pos);
            }
            if response.clicked_by(egui::PointerButton::Primary) {
                self.click_primary(doc, pos);
            }
            if response.double_clicked() {
                if let Some(id) = self.find_pin_at(doc, pos) {
                    self.show_wiring_for_pin(doc, id);
                } else if let Some(name) = self.find_part_at(doc, pos).map(|p| p.name.clone()) {
                    self.show_wiring_for_part(doc, &name);
                }
            }
        }
        if self.dragging {
            self.pan_by(delta);
            if delta != Vec2::ZERO || response.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
            if released || !ui.input(|i| i.pointer.any_down()) {
                self.dragging = false;
            }
        }
        let hovered = pointer.and_then(|pos| {
            (!self.dragging)
                .then(|| self.find_pin_at(doc, pos))
                .flatten()
        });
        if pointer.is_some() && !self.dragging {
            let text = hovered
                .map(|id| Self::hover_text(doc, id))
                .unwrap_or_default();
            self.emit(CanvasEvent::Hover(text));
        }
        self.paint(ui.painter_at(rect), rect, doc);
        let response = match hovered {
            Some(id) => response.on_hover_ui_at_pointer(|ui| {
                ui.label(
                    egui::RichText::new(Self::hover_text(doc, id))
                        .color(super::theme::NEON)
                        .font(regular(11.0)),
                );
            }),
            None => response,
        };
        self.context_menu(&response, doc);
    }

    fn handle_resize(&mut self, doc: &Document, size: Vec2) {
        let old = self.size;
        self.size = size;
        if size.x > 100.0 && size.y > 100.0 {
            if !self.initial_fit_done {
                self.initial_fit_done = true;
                self.zoom_to_fit(doc);
            } else if old.x > 0.0
                && old.y > 0.0
                && (size.x - old.x > 200.0 || size.y - old.y > 150.0)
            {
                self.pan_x += f64::from(size.x - old.x) / 2.0;
                self.pan_y += f64::from(size.y - old.y) / 2.0;
            }
        }
    }

    fn context_menu(&mut self, response: &egui::Response, doc: &Document) {
        let target = self.menu_target.clone();
        // The part to look up in the schematic: the one right-clicked (or the owner
        // of the right-clicked pin), else the part already selected.
        let schematic_part = match &target {
            MenuTarget::Pin(id) => Some(doc.board.pins[*id].part_name.clone()),
            MenuTarget::Part(name) => Some(name.clone()),
            MenuTarget::Nothing => self.selected_part.clone(),
        }
        .filter(|name| !name.is_empty());
        let schematic_loaded = self.schematic_loaded;
        response.context_menu(|ui| {
            ui.set_min_width(250.0);
            if let Some(name) = &schematic_part {
                let button = egui::Button::new(format!("🔍 Find in Schematic  [{name}]"));
                if ui
                    .add_enabled(schematic_loaded, button)
                    .on_disabled_hover_text("Open the schematic PDF first (Schematic tab below)")
                    .clicked()
                {
                    self.emit(CanvasEvent::FindInSchematic(name.clone()));
                    ui.close();
                }
                if !schematic_loaded {
                    ui.label(
                        egui::RichText::new("   Open a schematic PDF first")
                            .font(regular(10.5))
                            .color(Color32::from_rgb(130, 140, 150)),
                    );
                }
                ui.separator();
            }
            let mut wiring = false;
            match &target {
                MenuTarget::Pin(id) => {
                    let pin = &doc.board.pins[*id];
                    if ui
                        .button(format!(
                            "⚡ Show Connection Wiring  [{}.{}]",
                            pin.part_name, pin.pin_number
                        ))
                        .clicked()
                    {
                        self.show_wiring_for_pin(doc, *id);
                    }
                    wiring = true;
                }
                MenuTarget::Part(name) => {
                    if ui
                        .button(format!("⚡ Show Connection Wiring  [{name}]"))
                        .clicked()
                    {
                        self.show_wiring_for_part(doc, name);
                    }
                    wiring = true;
                }
                MenuTarget::Nothing => {}
            }
            if self.ratsnest_active {
                if ui.button("✕ Hide Connection Wiring").clicked() {
                    self.clear_wires();
                }
                wiring = true;
            }
            if wiring {
                ui.separator();
            }
            if ui.button("Flip the Board  (Space)").clicked() {
                self.flip_layer();
            }
            if ui.button("Flip Board Horizontally  (H)").clicked() {
                self.flip_horizontal();
            }
            if ui.button("Flip Board Vertically  (V)").clicked() {
                self.flip_vertical();
            }
            ui.separator();
            if ui.button("Rotate Clockwise  (R)").clicked() {
                self.rotate_cw();
            }
            if ui.button("Rotate Anticlockwise  (,)").clicked() {
                self.rotate_ccw();
            }
            ui.separator();
            if ui.button("Zoom to Fit  (F)").clicked() {
                self.zoom_to_fit(doc);
            }
        });
    }

    // === Rendering (paintEvent) ===

    fn paint(&self, painter: Painter, rect: Rect, doc: &Document) {
        painter.rect_filled(rect, 0.0, BG);
        let board = &doc.board;
        let t = self.frame(doc);
        let origin = rect.min;
        let screen = |x: f64, y: f64| {
            let (sx, sy) = t.to_screen(x, y);
            pos2(origin.x + sx as f32, origin.y + sy as f32)
        };
        let corners = [
            (0.0, 0.0),
            (f64::from(rect.width()), 0.0),
            (0.0, f64::from(rect.height())),
            (f64::from(rect.width()), f64::from(rect.height())),
        ]
        .map(|(x, y)| t.to_world(x, y));
        let vmin_x = corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min) - 30.0;
        let vmax_x = corners
            .iter()
            .map(|c| c.0)
            .fold(f64::NEG_INFINITY, f64::max)
            + 30.0;
        let vmin_y = corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min) - 30.0;
        let vmax_y = corners
            .iter()
            .map(|c| c.1)
            .fold(f64::NEG_INFINITY, f64::max)
            + 30.0;
        let visible = |x: f64, y: f64| vmin_x <= x && x <= vmax_x && vmin_y <= y && y <= vmax_y;
        let zoom = self.zoom;

        // 1. Board outline
        if self.show_outline {
            let stroke = Stroke::new(1.0, Color32::from_rgb(70, 70, 70));
            for seg in &board.outlines {
                if seg.x1.max(seg.x2) < vmin_x
                    || seg.x1.min(seg.x2) > vmax_x
                    || seg.y1.max(seg.y2) < vmin_y
                    || seg.y1.min(seg.y2) > vmax_y
                {
                    continue;
                }
                painter.line_segment([screen(seg.x1, seg.y1), screen(seg.x2, seg.y2)], stroke);
            }
        }

        // 2. Test points and vias on the current side
        let tp_radius = (3.2 * zoom).clamp(2.0, 7.5) as f32;
        for tp in &board.test_points {
            if tp.layer != self.current_layer || !visible(tp.x, tp.y) {
                continue;
            }
            let p = screen(tp.x, tp.y);
            if !self.selected_net.is_empty() && tp.net_name == self.selected_net {
                painter.circle(p, tp_radius * 1.25, VIA_NET, Stroke::new(1.0, VIA_NET));
            } else if self.show_test_points && zoom >= 0.10 {
                painter.circle_stroke(p, tp_radius, Stroke::new(1.0, VIA));
            }
        }

        // 3. Component outlines; their reference designators are fitted to the
        //    box (they grow and shrink with it) and drawn on top of the pins.
        let mut labels: HashMap<&str, PartLabel> = HashMap::new();
        for part in board.parts.values() {
            if part.layer != self.current_layer || (part.pins.is_empty() && !part.has_bbox()) {
                continue;
            }
            if part.max_x < vmin_x
                || part.min_x > vmax_x
                || part.max_y < vmin_y
                || part.min_y > vmax_y
            {
                continue;
            }
            let box_rect = Rect::from_two_pos(
                screen(part.min_x, part.min_y),
                screen(part.max_x, part.max_y),
            );
            let selected = self.selected_part.as_ref() == Some(&part.name);
            let destination = self.ratsnest_active && self.destination_parts.contains(&part.name);
            let connected = self.highlight_net_parts.contains(&part.name);
            let (stroke, text_color) = if selected {
                (
                    Stroke::new(1.8, PART_SELECTED),
                    Color32::from_rgba_unmultiplied(255, 255, 255, 230),
                )
            } else if destination {
                (
                    Stroke::new(2.0, DEST_PART),
                    Color32::from_rgba_unmultiplied(50, 255, 130, 230),
                )
            } else if connected {
                (
                    Stroke::new(1.5, PART_CONNECTED),
                    Color32::from_rgba_unmultiplied(230, 235, 10, 220),
                )
            } else {
                (
                    Stroke::new(1.0, PART_NORMAL),
                    Color32::from_rgba_unmultiplied(160, 160, 160, 210),
                )
            };
            painter.rect_stroke(box_rect, 0.0, stroke, StrokeKind::Middle);
            if self.show_labels
                && let Some(label) = PartLabel::fit(&painter, box_rect, &part.name, text_color)
            {
                labels.insert(part.name.as_str(), label);
            }
        }

        // 4. Pins and pads
        // Pads shrink with the zoom like everything else, so neighbouring pins
        // never run together; selected / highlighted pins stay visible.
        let pin_radius = (WORLD_PIN_RADIUS * zoom) as f32;
        let marked_radius = pin_radius.max(2.5);
        let mut pin_numbers: Vec<PinNumber> = Vec::new();
        if self.show_pins {
            let mut small = Mesh::default();
            for (id, pin) in board.pins.iter().enumerate() {
                if pin.layer != self.current_layer || !visible(pin.x, pin.y) {
                    continue;
                }
                let p = screen(pin.x, pin.y);
                let selected = self.selected_pin == Some(id);
                let in_net = !self.selected_net.is_empty() && pin.net_name == self.selected_net;
                let (fill, stroke, text) = if selected {
                    (
                        PIN_SELECTED,
                        Stroke::new(1.2, Color32::WHITE),
                        Color32::WHITE,
                    )
                } else if in_net {
                    (PIN_NET, Stroke::new(1.2, PIN_NET), Color32::BLACK)
                } else {
                    (Color32::BLACK, Stroke::new(1.0, PIN_BORDER), Color32::WHITE)
                };
                if !selected && !in_net {
                    if pin_radius < DOT_RADIUS {
                        // Far out: a faint dot the size of the pad.
                        let fade = (pin_radius / DOT_RADIUS).clamp(0.35, 1.0);
                        dot(
                            &mut small,
                            p,
                            pin_radius.max(0.5),
                            PIN_BORDER.gamma_multiply(fade),
                        );
                        continue;
                    }
                    if pin_radius < 4.0 {
                        ring(&mut small, p, pin_radius, PIN_BORDER, Color32::BLACK);
                        continue;
                    }
                }
                let pin_radius = if selected || in_net {
                    marked_radius
                } else {
                    pin_radius
                };
                painter.circle(p, pin_radius, fill, stroke);
                if pin_radius >= 5.5 && !pin.pin_number.is_empty() && pin.pin_number != "?" {
                    // Pin numbers scale with the pad like the part labels and are
                    // always shown; they are painted after the labels (step 4c).
                    let fit = Vec2::new(pin_radius * 1.45, pin_radius * 1.35);
                    if let Some(number) = fitted_text(&painter, &pin.pin_number, regular, fit, text)
                    {
                        pin_numbers.push(PinNumber { center: p, number });
                    }
                }
            }
            if !small.is_empty() {
                painter.add(small);
            }
        }

        // 4b. Part labels above the pads, clipped to their boxes
        for label in labels.into_values() {
            label.paint(&painter);
        }

        // 4c. Pin numbers on top of everything, plain digits with nothing behind
        //     them (also where a part label crosses the pad).
        for pin_number in pin_numbers {
            painter.add(pin_number.number.centered_at(pin_number.center));
        }

        // 5. Connection wiring
        if !self.wires.is_empty() {
            for wire in &self.wires {
                if (wire.destination_top && !self.wire_show_bot)
                    || (!wire.destination_top && !self.wire_show_top)
                {
                    continue;
                }
                let ((x1, y1), (x2, y2)) = (wire.from, wire.to);
                if x1.min(x2) > vmax_x
                    || x1.max(x2) < vmin_x
                    || y1.min(y2) > vmax_y
                    || y1.max(y2) < vmin_y
                {
                    continue;
                }
                let color = if wire.same { WIRE_SAME } else { WIRE_CROSS };
                painter.line_segment([screen(x1, y1), screen(x2, y2)], Stroke::new(1.2, color));
            }
            if self.ratsnest_truncated {
                let notice = format!(
                    "⚠ Showing {} of {} connections  (limit: {MAX_WIRES})",
                    self.wires.len(),
                    self.ratsnest_total
                );
                painter.text(
                    pos2(rect.min.x + 8.0, rect.max.y - 10.0),
                    Align2::LEFT_BOTTOM,
                    notice,
                    regular(pt(9.0)),
                    Color32::from_rgba_unmultiplied(255, 180, 0, 220),
                );
            }
            if self.show_pins {
                for (&id, &(same, cross)) in &self.pin_wire_type {
                    let pin = &board.pins[id];
                    if !visible(pin.x, pin.y) {
                        continue;
                    }
                    let p = screen(pin.x, pin.y);
                    if same && cross {
                        painter.add(Shape::convex_polygon(
                            half_disc(p, pin_radius, true),
                            WIRE_SAME,
                            Stroke::NONE,
                        ));
                        painter.add(Shape::convex_polygon(
                            half_disc(p, pin_radius, false),
                            WIRE_CROSS,
                            Stroke::NONE,
                        ));
                        painter.circle_stroke(
                            p,
                            pin_radius,
                            Stroke::new(0.8, Color32::from_rgba_unmultiplied(255, 255, 255, 120)),
                        );
                    } else if same {
                        painter.circle(
                            p,
                            pin_radius,
                            WIRE_SAME,
                            Stroke::new(1.0, Color32::from_rgb(14, 246, 253)),
                        );
                    } else if cross {
                        painter.circle(
                            p,
                            pin_radius,
                            WIRE_CROSS,
                            Stroke::new(1.0, Color32::from_rgb(255, 140, 0)),
                        );
                    }
                }
            }
        }

        // 6. Centre crosshair
        if self.show_crosshair {
            let c = rect.center();
            let stroke = Stroke::new(1.0, CROSSHAIR);
            painter.line_segment([c - vec2(10.0, 0.0), c + vec2(10.0, 0.0)], stroke);
            painter.line_segment([c - vec2(0.0, 10.0), c + vec2(0.0, 10.0)], stroke);
        }
    }
}

impl Default for BoardCanvas {
    fn default() -> Self {
        Self::new()
    }
}

/// Parts from formats without a placement (BDV, BRD, ASC) have x = y = 0;
/// centre those on their outline instead of the board origin.
fn part_anchor(part: &Part) -> (f64, f64) {
    if part.x == 0.0 && part.y == 0.0 && part.has_bbox() {
        (
            (part.min_x + part.max_x) / 2.0,
            (part.min_y + part.max_y) / 2.0,
        )
    } else {
        (part.x, part.y)
    }
}

#[derive(Clone, Copy)]
#[allow(clippy::wrong_self_convention)]
struct Transform {
    bcx: f64,
    bcy: f64,
    flip_h: bool,
    flip_v: bool,
    rotated: bool,
    cos: f64,
    sin: f64,
    zoom: f64,
    pan_x: f64,
    pan_y: f64,
}

#[allow(clippy::wrong_self_convention)]
impl Transform {
    fn to_screen(&self, mut x: f64, mut y: f64) -> (f64, f64) {
        if self.flip_h {
            x = self.bcx - (x - self.bcx);
        }
        if self.flip_v {
            y = self.bcy - (y - self.bcy);
        }
        if self.rotated {
            let (dx, dy) = (x - self.bcx, y - self.bcy);
            x = self.bcx + (dx * self.cos - dy * self.sin);
            y = self.bcy + (dx * self.sin + dy * self.cos);
        }
        (x * self.zoom + self.pan_x, y * self.zoom + self.pan_y)
    }

    fn to_world(&self, sx: f64, sy: f64) -> (f64, f64) {
        let mut x = (sx - self.pan_x) / self.zoom;
        let mut y = (sy - self.pan_y) / self.zoom;
        if self.rotated {
            let (dx, dy) = (x - self.bcx, y - self.bcy);
            // Inverse rotation: cos(-a) = cos(a), sin(-a) = -sin(a).
            x = self.bcx + (dx * self.cos + dy * self.sin);
            y = self.bcy + (-dx * self.sin + dy * self.cos);
        }
        if self.flip_v {
            y = self.bcy - (y - self.bcy);
        }
        if self.flip_h {
            x = self.bcx - (x - self.bcx);
        }
        (x, y)
    }
}

/// A small pin ring (light border, black centre) as raw triangles; used when
/// the zoomed-out board shows tens of thousands of pins.
fn ring(mesh: &mut Mesh, center: Pos2, radius: f32, border: Color32, fill: Color32) {
    const N: usize = 10;
    // The outline gets thinner with the pad, so small pads stay open rings.
    let line = (radius * 0.35).clamp(0.6, 1.0);
    let base = mesh.vertices.len() as u32;
    mesh.colored_vertex(center, fill);
    for i in 0..N {
        let angle = i as f32 * std::f32::consts::TAU / N as f32;
        mesh.colored_vertex(
            center + Vec2::angled(angle) * (radius - line).max(0.3),
            fill,
        );
    }
    for i in 0..N {
        let angle = i as f32 * std::f32::consts::TAU / N as f32;
        mesh.colored_vertex(center + Vec2::angled(angle) * radius, border);
    }
    let n = N as u32;
    for i in 0..n {
        let next = (i + 1) % n;
        mesh.add_triangle(base, base + 1 + i, base + 1 + next);
        mesh.add_triangle(base + 1 + i, base + 1 + n + i, base + 1 + n + next);
        mesh.add_triangle(base + 1 + i, base + 1 + n + next, base + 1 + next);
    }
}

/// A small filled disc (far zoomed-out pins) as raw triangles.
fn dot(mesh: &mut Mesh, center: Pos2, radius: f32, color: Color32) {
    const N: u32 = 6;
    let base = mesh.vertices.len() as u32;
    mesh.colored_vertex(center, color);
    for i in 0..N {
        let angle = i as f32 * std::f32::consts::TAU / N as f32;
        mesh.colored_vertex(center + Vec2::angled(angle) * radius, color);
    }
    for i in 0..N {
        mesh.add_triangle(base, base + 1 + i, base + 1 + (i + 1) % N);
    }
}

fn half_disc(center: Pos2, radius: f32, left: bool) -> Vec<Pos2> {
    let start: f32 = if left { 90.0 } else { 270.0 };
    let mut points = vec![center];
    for i in 0..=16 {
        let angle = (start + 180.0 * i as f32 / 16.0).to_radians();
        points.push(pos2(
            center.x + radius * angle.cos(),
            center.y - radius * angle.sin(),
        ));
    }
    points
}

// === Zoom-proportional text ===

/// Reference size used to measure a string before fitting it.
const MEASURE_SIZE: f32 = 32.0;
/// Below this on-screen size a label is unreadable and is skipped.
const MIN_TEXT_SIZE: f32 = 4.5;
/// Largest size rasterised by the font atlas; bigger text is scaled up from it.
const MAX_RASTER_SIZE: f32 = 256.0;

/// Font size to rasterise for an on-screen `target` size. Small sizes are
/// rounded to half points (sharp); large sizes snap to a few geometric steps so
/// continuous zooming reuses the same glyphs instead of filling the font atlas.
fn raster_size(target: f32) -> f32 {
    if target <= 20.0 {
        return (target * 2.0).round().max(1.0) / 2.0;
    }
    let steps = (target / 20.0).ln() / 1.2_f32.ln();
    (20.0 * 1.2_f32.powf(steps.ceil())).min(MAX_RASTER_SIZE)
}

/// On-screen font size that makes text measured as `measured` (at
/// [`MEASURE_SIZE`]) fit inside `available`.
fn fitted_size(measured: Vec2, available: Vec2) -> f32 {
    if measured.x <= 0.0 || measured.y <= 0.0 {
        return 0.0;
    }
    MEASURE_SIZE * (available.x / measured.x).min(available.y / measured.y)
}

/// A laid-out string scaled to an exact on-screen size.
struct FittedText {
    galley: std::sync::Arc<egui::Galley>,
    scale: f32,
    color: Color32,
}

impl FittedText {
    /// Final on-screen size of the unrotated text.
    fn size(&self) -> Vec2 {
        self.galley.size() * self.scale
    }

    /// Text shape with its top-left corner at `pos`, optionally rotated about it.
    fn shape_at(&self, pos: Pos2, angle: f32) -> Shape {
        let mut shape = egui::epaint::TextShape::new(Pos2::ZERO, self.galley.clone(), self.color)
            .with_angle(angle);
        shape.transform(egui::emath::TSTransform::new(pos.to_vec2(), self.scale));
        Shape::Text(shape)
    }

    fn centered_at(&self, center: Pos2) -> Shape {
        self.shape_at(center - self.size() / 2.0, 0.0)
    }
}

/// Lay out `text` so that it fills `available` (width × height) as far as its
/// aspect ratio allows; `None` when it would be too small to read.
fn fitted_text(
    painter: &Painter,
    text: &str,
    font: fn(f32) -> egui::FontId,
    available: Vec2,
    color: Color32,
) -> Option<FittedText> {
    let measured = painter
        .layout_no_wrap(text.to_owned(), font(MEASURE_SIZE), color)
        .size();
    let target = fitted_size(measured, available);
    if !target.is_finite() || target < MIN_TEXT_SIZE {
        return None;
    }
    let raster = raster_size(target);
    let galley = painter.layout_no_wrap(text.to_owned(), font(raster), color);
    Some(FittedText {
        galley,
        scale: target / raster,
        color,
    })
}

/// A pin number waiting to be painted over the part labels.
struct PinNumber {
    center: Pos2,
    number: FittedText,
}

/// A reference designator fitted to its part outline: along the long side,
/// rotated for tall parts, like professional board viewers.
struct PartLabel {
    text: FittedText,
    box_rect: Rect,
    vertical: bool,
}

impl PartLabel {
    /// Share of the long side the text may span.
    const LENGTH_FILL: f32 = 0.82;
    /// Share of the short side the text line (incl. leading) may use.
    const HEIGHT_FILL: f32 = 0.70;

    fn fit(painter: &Painter, box_rect: Rect, name: &str, color: Color32) -> Option<Self> {
        let (w, h) = (box_rect.width(), box_rect.height());
        let vertical = h > w * 1.3;
        let (long, short) = if vertical { (h, w) } else { (w, h) };
        let available = Vec2::new(long * Self::LENGTH_FILL, short * Self::HEIGHT_FILL);
        let text = fitted_text(painter, name, semibold, available, color)?;
        Some(Self {
            text,
            box_rect,
            vertical,
        })
    }

    fn paint(&self, painter: &Painter) {
        let clipped = painter.with_clip_rect(self.box_rect.intersect(painter.clip_rect()));
        let shape = if self.vertical {
            let size = self.text.size();
            let anchor = self.box_rect.center() + vec2(-size.y / 2.0, size.x / 2.0);
            self.text.shape_at(anchor, -std::f32::consts::FRAC_PI_2)
        } else {
            self.text.centered_at(self.box_rect.center())
        };
        clipped.add(shape);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn sample() -> (Document, BoardCanvas) {
        let doc = Document::open(Path::new("samples/test_sample.bdv")).unwrap();
        let mut canvas = BoardCanvas::new();
        canvas.handle_resize(&doc, vec2(800.0, 600.0));
        (doc, canvas)
    }

    #[test]
    fn labels_scale_with_the_part_box() {
        // The fitted size is proportional to the box: zooming 4× makes the text 4× larger.
        let measured = vec2(120.0, 40.0);
        let small = fitted_size(measured, vec2(60.0, 30.0));
        let large = fitted_size(measured, vec2(240.0, 120.0));
        assert!((large / small - 4.0).abs() < 1e-4);
        // Width-limited vs height-limited boxes.
        assert!((fitted_size(measured, vec2(120.0, 1000.0)) - MEASURE_SIZE).abs() < 1e-4);
        assert!((fitted_size(measured, vec2(1000.0, 20.0)) - MEASURE_SIZE / 2.0).abs() < 1e-4);
        // Raster sizes come from a small set and are never far from the target.
        let mut rasters = Vec::new();
        for step in 0..4000 {
            let target = 4.5 + step as f32 * 0.25;
            let raster = raster_size(target);
            assert!(raster <= MAX_RASTER_SIZE);
            if target <= MAX_RASTER_SIZE {
                assert!(raster >= target - 0.25 && raster <= target * 1.2 + 0.01);
            }
            if !rasters.contains(&raster.to_bits()) {
                rasters.push(raster.to_bits());
            }
        }
        assert!(rasters.len() < 50, "{} raster sizes", rasters.len());
    }

    #[test]
    fn fit_transform_matches_python_and_round_trips() {
        let (doc, mut canvas) = sample();
        let fit = canvas.fit_zoom(&doc);
        assert!((canvas.zoom - fit).abs() < 1e-12);
        for (layer, flip_v, turns) in [
            (Layer::Top, false, 0),
            (Layer::Bottom, true, 1),
            (Layer::Top, true, 3),
        ] {
            canvas.set_layer(layer);
            canvas.flip_v = flip_v;
            canvas.rotation_deg = turns * 90;
            let t = canvas.frame(&doc);
            let (sx, sy) = t.to_screen(41_234.0, 55_000.0);
            let (wx, wy) = t.to_world(sx, sy);
            assert!((wx - 41_234.0).abs() < 1e-6 && (wy - 55_000.0).abs() < 1e-6);
        }
        canvas.rotation_deg = 0;
        canvas.zoom_in(&doc);
        assert!((canvas.zoom / fit - 1.6).abs() < 1e-9);
        for _ in 0..30 {
            canvas.zoom_out(&doc);
        }
        assert!((canvas.zoom / fit - 0.85).abs() < 1e-9);
    }

    #[test]
    fn selection_flow_and_wiring_match_python_rules() {
        let (doc, mut canvas) = sample();
        // U1 pin 1 (VCC) on top.
        let t = canvas.frame(&doc);
        let pos = t.to_screen(20_000.0, 20_000.0);
        let id = canvas.find_pin_at(&doc, pos).unwrap();
        canvas.take_events();
        canvas.select_pin(&doc, id, false);
        assert_eq!(
            canvas.take_events(),
            [
                CanvasEvent::NetSelected("VCC".into()),
                CanvasEvent::PinSelected(Some(0))
            ]
        );
        assert_eq!(canvas.selected_part.as_deref(), Some("U1"));
        assert!(
            canvas.highlight_net_parts.contains("R1") && canvas.highlight_net_parts.contains("C1")
        );
        canvas.show_wiring_for_pin(&doc, id);
        assert_eq!(canvas.wires.len(), 2);
        assert_eq!(canvas.wires.iter().filter(|w| !w.same).count(), 1);
        canvas.clear_wires();
        assert!(!canvas.ratsnest_active && canvas.selected_pin.is_some());
        // The bottom pin is not hit while viewing the top side.
        let c1 = canvas.frame(&doc).to_screen(50_000.0, 60_000.0);
        assert_eq!(canvas.find_pin_at(&doc, c1), None);
        canvas.flip_layer();
        let c1 = canvas.frame(&doc).to_screen(50_000.0, 60_000.0);
        assert_eq!(canvas.find_pin_at(&doc, c1), Some(6));
    }

    #[test]
    fn focus_part_zooms_in_and_centres_it() {
        let (doc, mut canvas) = sample();
        assert_eq!(canvas.zoom_percent(&doc), 100.0);
        // A part as wide as the board never zooms out past "fit".
        canvas.focus_part(&doc, "U1");
        assert!(canvas.zoom >= canvas.fit_zoom(&doc) - 1e-12);
        canvas.focus_part(&doc, "R1");
        let part = &doc.board.parts["R1"];
        let (_, high) = canvas.zoom_limits(&doc);
        assert!(canvas.zoom > canvas.fit_zoom(&doc) && canvas.zoom <= high);
        assert!(canvas.zoom_percent(&doc) > 100.0);
        // The part's middle is in the middle of the view.
        let (cx, cy) = (
            (part.min_x + part.max_x) / 2.0,
            (part.min_y + part.max_y) / 2.0,
        );
        let (sx, sy) = canvas.frame(&doc).to_screen(cx, cy);
        assert!(
            (sx - 400.0).abs() < 1e-6 && (sy - 300.0).abs() < 1e-6,
            "{sx} {sy}"
        );
        // About a third of the view, or the closest the zoom limit allows.
        let extent = (part.max_x - part.min_x).max(part.max_y - part.min_y) * canvas.zoom;
        assert!(extent <= 600.0 * FOCUS_FILL + 1e-6);
        assert!(canvas.take_events().contains(&CanvasEvent::ZoomChanged));
    }

    #[test]
    fn drag_speed_scales_panning() {
        let (_, mut canvas) = sample();
        let (x, y) = (canvas.pan_x, canvas.pan_y);
        canvas.drag_speed = 2.5;
        canvas.pan_by(vec2(10.0, -4.0));
        assert!((canvas.pan_x - x - 25.0).abs() < 1e-9);
        assert!((canvas.pan_y - y + 10.0).abs() < 1e-9);
    }

    #[test]
    fn dragging_pans_from_parts_pins_and_empty_board() {
        let (doc, mut canvas) = sample();
        let on_pin = canvas.frame(&doc).to_screen(20_000.0, 20_000.0);
        for start in [on_pin, (2.0, 2.0)] {
            let (pan_x, pan_y) = (canvas.pan_x, canvas.pan_y);
            canvas.press_primary(&doc, start);
            assert!(canvas.dragging, "press at {start:?} must start panning");
            canvas.pan_by(vec2(35.0, -20.0));
            assert!((canvas.pan_x - pan_x - 35.0).abs() < 1e-9);
            assert!((canvas.pan_y - pan_y + 20.0).abs() < 1e-9);
            canvas.dragging = false;
        }
        // Pressing on the pin selected it; panning from empty board kept it.
        assert_eq!(canvas.selected_part.as_deref(), Some("U1"));
        assert!(canvas.selected_pin.is_some());
        // A plain click on empty board clears it, a click on the part keeps it.
        let on_pin = canvas.frame(&doc).to_screen(20_000.0, 20_000.0);
        canvas.click_primary(&doc, on_pin);
        assert_eq!(canvas.selected_part.as_deref(), Some("U1"));
        canvas.click_primary(&doc, (2.0, 2.0));
        assert_eq!(canvas.selected_part, None);
    }
}
