//! Port of `app/ui/side_panel.py`: Part / Net tables with filters, and the
//! component pinout and net pin detail pages.
use super::theme::{
    self, BORDER, CYAN, HEADER_BG, MUTED, NEON, SELECTION, TABLE_ALT, TABLE_BG, TABLE_GRID, bold,
    hex, pt, regular, semibold,
};
use boardviewer::document::Document;
use boardviewer::models::{Board, Net, Part, Pin, PinId};
use eframe::egui::{
    self, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, TextEdit, Vec2, pos2, vec2,
};

/// Signals emitted by the side panel.
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, PartialEq)]
pub enum PanelEvent {
    PartSelected(String),
    PinSelected(PinId),
    NetPinSelected(PinId, bool),
    NetSelected(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Tabs,
    PartDetail,
    NetDetail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListTab {
    Part,
    Net,
}

const ROW: f32 = 25.0;
const HEADER: f32 = 26.0;
const MAX_LIST_ROWS: usize = 1001;

/// A bounded sample for the Info cells, not the actual net list. The table
/// always retains every pin ID, even for large power and ground nets.
#[derive(Default)]
struct NetExamples {
    name: Option<String>,
    by_part: Vec<PinId>,
    first: Vec<PinId>,
}

impl NetExamples {
    fn prepare(&mut self, board: &Board, net: &Net) {
        if self.name.as_deref() == Some(&net.name) {
            return;
        }
        self.name = Some(net.name.clone());
        self.by_part.clear();
        self.first.clear();
        for &id in &net.pins {
            let pin = &board.pins[id];
            if pin.part_name.trim().is_empty() || pin.pin_number.trim().is_empty() {
                continue;
            }
            if self.first.len() < 4 {
                self.first.push(id);
            }
            if self.by_part.len() < 4
                && !self
                    .by_part
                    .iter()
                    .any(|&other| board.pins[other].part_name == pin.part_name)
            {
                self.by_part.push(id);
            }
            if self.by_part.len() == 4 {
                break;
            }
        }
    }

    fn row_info(
        &self,
        board: &Board,
        net: &Net,
        id: PinId,
        selected: Option<PinId>,
    ) -> (String, String) {
        let pin = &board.pins[id];
        let description = board
            .parts
            .get(&pin.part_name)
            .map(|part| {
                [part.value.trim(), part.part_type.trim()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
            .unwrap_or_default();
        let endpoint = |p: &Pin| format!("{}.{}", p.part_name, p.pin_number);
        let named_nc = matches!(
            net.name.trim().to_ascii_uppercase().as_str(),
            "NC" | "N/C" | "N.C." | "NO_CONNECT" | "NO CONNECT"
        );
        let (short, detail) = if named_nc {
            (
                format!("{} · no connect", net.name),
                "Shared NC labels do not establish an electrical connection.".to_owned(),
            )
        } else if net.pins.len() == 1 {
            (
                format!("{} · single pin", net.name),
                "No other pin listed on this net.".to_owned(),
            )
        } else {
            let mut examples = Vec::with_capacity(2);
            // Prefer the selected endpoint as the reference for other rows.
            // Membership comes from net.pins, not a guessed physical trace.
            for other in selected
                .into_iter()
                .chain(
                    self.by_part
                        .iter()
                        .copied()
                        .filter(|&i| board.pins[i].part_name != pin.part_name),
                )
                .chain(self.first.iter().copied())
            {
                let peer = &board.pins[other];
                if other == id
                    || (pin.part_name == peer.part_name && pin.pin_number == peer.pin_number)
                {
                    continue;
                }
                let label = endpoint(peer);
                if !examples.contains(&label) {
                    examples.push(label);
                }
                if examples.len() == 2 {
                    break;
                }
            }
            if examples.is_empty() {
                (
                    format!("On {}", net.name),
                    format!(
                        "{} pin entries; see RefDes and Pin for all listed endpoints.",
                        net.pins.len()
                    ),
                )
            } else {
                let more = if net.pins.len() - 1 > examples.len() {
                    ", …"
                } else {
                    ""
                };
                let preview = format!("{}{more}", examples.join(", "));
                (
                    format!("↔ {preview}"),
                    format!(
                        "Other pins on {}: {preview}\nThe table lists all {} pin entries.",
                        net.name,
                        net.pins.len()
                    ),
                )
            }
        };
        let mut tip = format!(
            "{} · {} · {}\n{detail}",
            endpoint(pin),
            pin.layer.name(),
            net.name
        );
        if !description.is_empty() {
            tip.push('\n');
            tip.push_str(&description);
            (description, tip)
        } else {
            (short, tip)
        }
    }
}

pub struct SidePanel {
    page: Page,
    tab: ListTab,
    part_filter: String,
    net_filter: String,
    part_preview: bool,
    net_preview: bool,
    part_rows: Vec<String>,
    net_rows: Vec<String>,
    selected_part_row: Option<usize>,
    selected_net_row: Option<usize>,
    current_part: Option<String>,
    sorted_pins: Vec<PinId>,
    active_pin_row: Option<usize>,
    scroll_to_active: bool,
    current_net: Option<String>,
    net_examples: NetExamples,
    selected_net_pin_row: Option<usize>,
    scroll_net_to: Option<usize>,
    events: Vec<PanelEvent>,
}

/// Python `pin_sort_key`: numbers, then letter+number (A1, B12), then text.
pub fn pin_sort_key(number: &str) -> (u8, String, u128, String) {
    if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) {
        return (
            0,
            String::new(),
            number.parse().unwrap_or(u128::MAX),
            String::new(),
        );
    }
    let letters = number.bytes().take_while(u8::is_ascii_alphabetic).count();
    let digits = &number[letters..];
    if letters > 0 && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        return (
            1,
            number[..letters].to_owned(),
            digits.parse().unwrap_or(u128::MAX),
            String::new(),
        );
    }
    (2, String::new(), 0, number.to_owned())
}

impl SidePanel {
    pub fn new(doc: &Document) -> Self {
        let mut panel = Self {
            page: Page::Tabs,
            tab: ListTab::Part,
            part_filter: String::new(),
            net_filter: String::new(),
            part_preview: false,
            net_preview: false,
            part_rows: Vec::new(),
            net_rows: Vec::new(),
            selected_part_row: None,
            selected_net_row: None,
            current_part: None,
            sorted_pins: Vec::new(),
            active_pin_row: None,
            scroll_to_active: false,
            current_net: None,
            net_examples: NetExamples::default(),
            selected_net_pin_row: None,
            scroll_net_to: None,
            events: Vec::new(),
        };
        panel.populate_parts(doc);
        panel.populate_nets(doc);
        panel
    }

    pub fn take_events(&mut self) -> Vec<PanelEvent> {
        std::mem::take(&mut self.events)
    }

    fn populate_parts(&mut self, doc: &Document) {
        let filter = theme_lower(&self.part_filter);
        self.part_rows = doc
            .part_names
            .iter()
            .filter(|n| filter.is_empty() || n.to_lowercase().contains(&filter))
            .take(MAX_LIST_ROWS)
            .cloned()
            .collect();
        self.selected_part_row = None;
    }

    fn populate_nets(&mut self, doc: &Document) {
        let filter = theme_lower(&self.net_filter);
        self.net_rows = doc
            .net_names
            .iter()
            .filter(|n| filter.is_empty() || n.to_lowercase().contains(&filter))
            .take(MAX_LIST_ROWS)
            .cloned()
            .collect();
        self.selected_net_row = None;
    }

    /// `show_part_pins(part, active_pin)`; `None` returns to the list page.
    pub fn show_part_pins(
        &mut self,
        doc: &Document,
        part: Option<&str>,
        active_pin: Option<PinId>,
    ) {
        let Some(part) = part.and_then(|name| doc.board.parts.get(name)) else {
            self.current_part = None;
            self.current_net = None;
            self.sorted_pins.clear();
            self.active_pin_row = None;
            self.selected_net_pin_row = None;
            self.scroll_net_to = None;
            self.page = Page::Tabs;
            return;
        };
        if self.current_part.as_deref() != Some(&part.name) {
            self.current_part = Some(part.name.clone());
            self.sorted_pins.clone_from(&part.pins);
            self.sorted_pins
                .sort_by_cached_key(|&id| pin_sort_key(&doc.board.pins[id].pin_number));
        }
        self.page = Page::PartDetail;
        let pin = active_pin.or_else(|| default_part_pin(&doc.board, &self.sorted_pins));
        self.active_pin_row = pin.and_then(|id| self.sorted_pins.iter().position(|&p| p == id));
        self.current_net = self
            .part_pin()
            .map(|p| &doc.board.pins[p].net_name)
            .filter(|n| doc.board.nets.contains_key(*n))
            .cloned();
        self.scroll_to_active = self.active_pin_row.is_some();
        self.selected_net_pin_row = None;
        self.scroll_net_to = None;
    }

    fn part_pin(&self) -> Option<PinId> {
        self.active_pin_row
            .and_then(|row| self.sorted_pins.get(row).copied())
    }

    pub fn follow_pin(&mut self, doc: &Document, part: Option<&str>, pin: Option<PinId>) {
        self.show_part_pins(doc, part, pin);
        if let Some(id) = pin {
            let name = &doc.board.pins[id].net_name;
            if doc.board.nets.contains_key(name) {
                self.enter_net(doc, name, Some(id));
            }
        }
    }

    /// Back to the full Parts list with no filter or highlighted row.
    pub fn reset(&mut self, doc: &Document) {
        self.page = Page::Tabs;
        self.tab = ListTab::Part;
        self.part_filter.clear();
        self.net_filter.clear();
        self.selected_part_row = None;
        self.selected_net_row = None;
        self.current_part = None;
        self.current_net = None;
        self.active_pin_row = None;
        self.selected_net_pin_row = None;
        self.scroll_net_to = None;
        self.populate_parts(doc);
        self.populate_nets(doc);
    }

    pub fn show_net_pins(&mut self, doc: &Document, net_name: &str) {
        self.enter_net(doc, net_name, self.part_pin());
    }

    fn enter_net(&mut self, doc: &Document, net_name: &str, pin: Option<PinId>) {
        let Some(net) = doc.board.nets.get(net_name) else {
            return;
        };
        self.current_net = Some(net_name.to_owned());
        self.page = Page::NetDetail;
        self.net_examples.prepare(&doc.board, net);
        self.selected_net_pin_row = pin.and_then(|id| net.pins.iter().position(|&p| p == id));
        self.scroll_net_to = self.selected_net_pin_row;
    }

    fn detail_tabs(&mut self, ui: &mut egui::Ui, doc: &Document) {
        let net = self
            .current_net
            .as_ref()
            .and_then(|name| doc.board.nets.get(name));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if back_button(ui, "◀ List").clicked() {
                self.tab = if self.page == Page::NetDetail {
                    ListTab::Net
                } else {
                    ListTab::Part
                };
                self.page = Page::Tabs;
                return;
            }
            if ui
                .add_enabled_ui(self.current_part.is_some(), |ui| {
                    tab_button(ui, "Part", self.page == Page::PartDetail)
                })
                .inner
                .clicked()
                && self.page != Page::PartDetail
            {
                let part = self.current_part.clone();
                self.show_part_pins(doc, part.as_deref(), self.part_pin());
            } else if ui
                .add_enabled_ui(net.is_some(), |ui| {
                    tab_button(
                        ui,
                        &format!("Net ({})", net.map_or(0, |n| n.pins.len())),
                        self.page == Page::NetDetail,
                    )
                })
                .inner
                .clicked()
                && self.page != Page::NetDetail
                && let Some(net) = net
            {
                let pin = self.part_pin();
                self.enter_net(doc, &net.name, pin);
                if let Some(id) = pin {
                    self.events.push(PanelEvent::PinSelected(id));
                }
            }
        });
    }

    pub fn show(&mut self, ui: &mut egui::Ui, doc: &Document) {
        ui.add_space(4.0);
        if self.page != Page::Tabs {
            self.detail_tabs(ui, doc);
        }
        match self.page {
            Page::Tabs => self.list_page(ui, doc),
            Page::PartDetail => self.part_page(ui, doc),
            Page::NetDetail => self.net_page(ui, doc),
        }
    }

    fn list_page(&mut self, ui: &mut egui::Ui, doc: &Document) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (tab, label) in [(ListTab::Part, "Part"), (ListTab::Net, "Net")] {
                if tab_button(ui, label, self.tab == tab).clicked() {
                    self.tab = tab;
                }
            }
        });
        let pane = ui.available_rect_before_wrap();
        ui.painter().rect(
            pane,
            6.0,
            theme::WINDOW,
            Stroke::new(1.0, BORDER),
            StrokeKind::Inside,
        );
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(pane.shrink2(vec2(4.0, 5.0))),
            |ui| {
                let (filter, preview, hint) = match self.tab {
                    ListTab::Part => (
                        &mut self.part_filter,
                        &mut self.part_preview,
                        "Filter parts...",
                    ),
                    ListTab::Net => (
                        &mut self.net_filter,
                        &mut self.net_preview,
                        "Filter nets...",
                    ),
                };
                let mut changed = false;
                ui.horizontal(|ui| {
                    ui.checkbox(
                        preview,
                        egui::RichText::new("Preview")
                            .font(semibold(12.0))
                            .color(theme::TEXT_BRIGHT),
                    );
                    let edit = TextEdit::singleline(filter)
                        .hint_text(hint)
                        .desired_width(ui.available_width())
                        .margin(vec2(8.0, 5.0));
                    changed = ui.add(edit).changed();
                });
                if changed {
                    match self.tab {
                        ListTab::Part => self.populate_parts(doc),
                        ListTab::Net => self.populate_nets(doc),
                    }
                }
                ui.add_space(2.0);
                match self.tab {
                    ListTab::Part => self.part_table(ui, doc),
                    ListTab::Net => self.net_table(ui, doc),
                }
            },
        );
    }

    fn part_table(&mut self, ui: &mut egui::Ui, doc: &Document) {
        let names: Vec<&str> = self.part_rows.iter().map(String::as_str).collect();
        let ref_width = column_width(ui, names.iter().copied(), bold(12.0), "RefDes");
        let pins_width = column_width(
            ui,
            self.part_rows
                .iter()
                .map(|n| format!("{}p", doc.board.parts[n].pins.len()))
                .collect::<Vec<_>>()
                .iter()
                .map(String::as_str),
            regular(12.0),
            "Pins",
        );
        let columns = [ref_width, pins_width];
        let clicked = table(
            ui,
            "parts",
            &["RefDes", "Pins", "Info"],
            &columns,
            self.part_rows.len(),
            self.selected_part_row,
            None,
            false,
            |painter, row, cells, _| {
                let part = &doc.board.parts[&self.part_rows[row]];
                cell(
                    painter,
                    cells[0],
                    &part.name,
                    bold(12.0),
                    CYAN,
                    Align2::LEFT_CENTER,
                );
                cell(
                    painter,
                    cells[1],
                    &format!("{}p", part.pins.len()),
                    regular(12.0),
                    MUTED,
                    Align2::LEFT_CENTER,
                );
                cell(
                    painter,
                    cells[2],
                    &part_info(part),
                    regular(12.0),
                    theme::TEXT,
                    Align2::LEFT_CENTER,
                );
            },
        );
        if let Some(row) = clicked {
            self.selected_part_row = Some(row);
            let name = self.part_rows[row].clone();
            self.show_part_pins(doc, Some(&name), None);
            self.events.push(PanelEvent::PartSelected(name));
        }
    }

    fn net_table(&mut self, ui: &mut egui::Ui, doc: &Document) {
        let count_width = column_width(
            ui,
            self.net_rows
                .iter()
                .map(|n| doc.board.nets[n].pins.len().to_string())
                .collect::<Vec<_>>()
                .iter()
                .map(String::as_str),
            regular(12.0),
            "Pins",
        );
        let type_width = column_width(ui, ["Signal", "Power"].into_iter(), regular(12.0), "Type");
        let name_width = (ui.available_width() - count_width - type_width).max(60.0);
        let clicked = table(
            ui,
            "nets",
            &["NetName", "Pins", "Type"],
            &[name_width, count_width],
            self.net_rows.len(),
            self.selected_net_row,
            None,
            false,
            |painter, row, cells, _| {
                let net = &doc.board.nets[&self.net_rows[row]];
                let upper = net.name.to_uppercase();
                let color = if upper == "GND" || upper == "GROUND" {
                    hex(0x718096)
                } else if net.is_power {
                    hex(0xf43f5e)
                } else {
                    NEON
                };
                cell(
                    painter,
                    cells[0],
                    &net.name,
                    bold(12.0),
                    color,
                    Align2::LEFT_CENTER,
                );
                cell(
                    painter,
                    cells[1],
                    &net.pins.len().to_string(),
                    regular(12.0),
                    theme::TEXT,
                    Align2::LEFT_CENTER,
                );
                cell(
                    painter,
                    cells[2],
                    if net.is_power { "Power" } else { "Signal" },
                    regular(12.0),
                    theme::TEXT,
                    Align2::LEFT_CENTER,
                );
            },
        );
        if let Some(row) = clicked {
            self.selected_net_row = Some(row);
            let name = self.net_rows[row].clone();
            self.show_net_pins(doc, &name);
            self.events.push(PanelEvent::NetSelected(name));
        }
    }

    fn part_page(&mut self, ui: &mut egui::Ui, doc: &Document) {
        let Some(part) = self
            .current_part
            .as_ref()
            .and_then(|n| doc.board.parts.get(n))
        else {
            self.page = Page::Tabs;
            return;
        };
        let name = part.name.clone();
        ui.horizontal(|ui| {
            let header = ui.add(
                egui::Label::new(egui::RichText::new(&name).font(bold(15.0)).color(NEON))
                    .sense(Sense::click())
                    .truncate(),
            );
            if header.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if header.clicked() {
                self.events.push(PanelEvent::PartSelected(name.clone()));
            }
        });
        let details: Vec<String> = [
            part.value.clone(),
            part.part_type.clone(),
            format!("Layer: {}", part.layer.name()),
            format!("{} pins", part.pins.len()),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
        ui.add(
            egui::Label::new(
                egui::RichText::new(details.join(" | "))
                    .font(semibold(11.0))
                    .color(MUTED),
            )
            .truncate(),
        );
        ui.add_space(4.0);
        let scroll = self
            .scroll_to_active
            .then_some(self.active_pin_row)
            .flatten();
        self.scroll_to_active = false;
        let net_width = (ui.available_width() - 60.0).max(40.0);
        let pins = &self.sorted_pins;
        let clicked = table(
            ui,
            "pinout",
            &["Pin ▲", "NetName"],
            &[60.0, net_width],
            pins.len(),
            self.active_pin_row,
            scroll,
            true,
            |painter, row, cells, _| {
                let pin = &doc.board.pins[pins[row]];
                cell(
                    painter,
                    cells[0],
                    &pin.pin_number,
                    bold(pt(9.0)),
                    hex(0x38bdf8),
                    Align2::CENTER_CENTER,
                );
                let upper = pin.net_name.to_uppercase();
                let color = if upper == "GND" || upper == "GROUND" {
                    hex(0x718096)
                } else {
                    hex(0xe2e8f0)
                };
                cell(
                    painter,
                    cells[1],
                    &pin.net_name,
                    regular(pt(9.0)),
                    color,
                    Align2::LEFT_CENTER,
                );
            },
        );
        if let Some(row) = clicked {
            self.active_pin_row = Some(row);
            let id = self.sorted_pins[row];
            self.events.push(PanelEvent::PinSelected(id));
        }
    }

    fn net_page(&mut self, ui: &mut egui::Ui, doc: &Document) {
        let Some(net) = self
            .current_net
            .as_ref()
            .and_then(|n| doc.board.nets.get(n))
        else {
            self.page = Page::Tabs;
            return;
        };
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(&net.name).font(bold(14.0)).color(NEON));
            ui.checkbox(&mut self.net_preview, "Preview")
                .on_hover_text("Center the board on a pin when you click its row");
        });
        let selected_endpoint = self
            .selected_net_pin_row
            .and_then(|row| net.pins.get(row))
            .copied();
        let summary = if let Some(id) = selected_endpoint {
            let pin = &doc.board.pins[id];
            format!(
                "{}.{} · {} pin entries",
                pin.part_name,
                pin.pin_number,
                net.pins.len()
            )
        } else {
            format!("{} pin entries on this board", net.pins.len())
        };
        ui.label(
            egui::RichText::new(summary)
                .font(regular(11.0))
                .color(MUTED),
        );
        ui.add_space(4.0);
        // Borrow the complete net and render only visible rows. No per-frame
        // allocation or text measurement proportional to the size of the net.
        let width = ui.available_width();
        let clicked = table(
            ui,
            "netpins",
            &["Side", "RefDes", "Pin", "Info"],
            &[
                38.0,
                (width * 0.24).clamp(58.0, 100.0),
                (width * 0.17).clamp(44.0, 76.0),
            ],
            net.pins.len(),
            self.selected_net_pin_row,
            self.scroll_net_to.take(),
            true,
            |painter, row, cells, response| {
                let pin = &doc.board.pins[net.pins[row]];
                let side = match pin.layer {
                    boardviewer::models::Layer::Top => "T",
                    boardviewer::models::Layer::Bottom => "B",
                    boardviewer::models::Layer::Both => "T/B",
                };
                cell(
                    painter,
                    cells[0],
                    side,
                    regular(12.0),
                    MUTED,
                    Align2::LEFT_CENTER,
                );
                cell(
                    painter,
                    cells[1],
                    &pin.part_name,
                    semibold(12.0),
                    CYAN,
                    Align2::LEFT_CENTER,
                );
                cell(
                    painter,
                    cells[2],
                    &pin.pin_number,
                    regular(12.0),
                    CYAN,
                    Align2::LEFT_CENTER,
                );
                let (info, details) =
                    self.net_examples
                        .row_info(&doc.board, net, net.pins[row], selected_endpoint);
                response.clone().on_hover_text(details);
                cell(
                    painter,
                    cells[3],
                    &info,
                    regular(12.0),
                    theme::TEXT,
                    Align2::LEFT_CENTER,
                );
            },
        );
        if let Some(row) = clicked {
            self.selected_net_pin_row = Some(row);
            self.events
                .push(PanelEvent::NetPinSelected(net.pins[row], self.net_preview));
        }
    }
}

/// Same reference pin in the toolbar and inspector when a part body is selected.
pub(super) fn default_part_pin(board: &Board, sorted: &[PinId]) -> Option<PinId> {
    sorted
        .iter()
        .copied()
        .find(|&id| board.pins[id].pin_number.trim() == "1")
        .or_else(|| sorted.iter().copied().find(|&id| board.pins[id].is_pin_one))
        .or_else(|| sorted.first().copied())
}

fn theme_lower(filter: &str) -> String {
    boardviewer::parsers::pytext::strip(filter).to_lowercase()
}

fn part_info(part: &Part) -> String {
    [&part.value, &part.part_type]
        .into_iter()
        .find(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| part.layer.name().to_owned())
}

/// `QHeaderView::ResizeToContents` for one column.
fn column_width<'a>(
    ui: &egui::Ui,
    values: impl Iterator<Item = &'a str>,
    font: FontId,
    header: &str,
) -> f32 {
    let mut width = ui
        .painter()
        .layout_no_wrap(header.to_owned(), bold(11.0), Color32::WHITE)
        .size()
        .x
        + 14.0;
    for value in values {
        width = width.max(
            ui.painter()
                .layout_no_wrap(value.to_owned(), font.clone(), Color32::WHITE)
                .size()
                .x
                + 14.0,
        );
    }
    width
}

fn cell(
    painter: &egui::Painter,
    rect: Rect,
    text: &str,
    font: FontId,
    color: Color32,
    align: Align2,
) {
    let inner = rect.shrink2(vec2(6.0, 0.0));
    let pos = align.pos_in_rect(&inner);
    painter
        .with_clip_rect(rect.intersect(painter.clip_rect()))
        .text(pos, align, text, font, color);
}

/// A Qt `QTableWidget` with fixed leading columns and a stretching last column.
#[allow(clippy::too_many_arguments)]
fn table(
    ui: &mut egui::Ui,
    id: &str,
    headers: &[&str],
    fixed: &[f32],
    rows: usize,
    selected: Option<usize>,
    scroll_to: Option<usize>,
    alternate: bool,
    mut paint_row: impl FnMut(&egui::Painter, usize, &[Rect], &egui::Response),
) -> Option<usize> {
    let outer = ui.available_rect_before_wrap();
    ui.painter().rect(
        outer,
        6.0,
        TABLE_BG,
        Stroke::new(1.0, BORDER),
        StrokeKind::Inside,
    );
    let inner = outer.shrink(1.0);
    let width = inner.width();
    let splits = |x0: f32| -> Vec<Rect> {
        let mut x = x0;
        let mut cells = Vec::new();
        for (i, _) in headers.iter().enumerate() {
            let w = if i < fixed.len() {
                fixed[i]
            } else {
                (inner.max.x - x).max(20.0)
            };
            cells.push(Rect::from_min_size(pos2(x, 0.0), vec2(w, 0.0)));
            x += w;
        }
        cells
    };
    let header_rect = Rect::from_min_size(inner.min, vec2(width, HEADER));
    let painter = ui.painter_at(inner);
    painter.rect_filled(
        header_rect,
        egui::CornerRadius {
            nw: 5,
            ne: 5,
            sw: 0,
            se: 0,
        },
        HEADER_BG,
    );
    for (i, column) in splits(inner.min.x).iter().enumerate() {
        let r = Rect::from_min_max(
            pos2(column.min.x, header_rect.min.y),
            pos2(column.max.x.min(inner.max.x), header_rect.max.y),
        );
        painter.line_segment([r.right_top(), r.right_bottom()], Stroke::new(1.0, BORDER));
        cell(
            &painter,
            r,
            headers[i],
            bold(11.0),
            CYAN,
            Align2::LEFT_CENTER,
        );
    }
    painter.line_segment(
        [header_rect.left_bottom(), header_rect.right_bottom()],
        Stroke::new(1.0, BORDER),
    );
    let body = Rect::from_min_max(pos2(inner.min.x, header_rect.max.y), inner.max);
    let mut clicked = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = egui::ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, false]);
        if let Some(row) = scroll_to {
            let spacing = ui.spacing().item_spacing.y;
            area = area.vertical_scroll_offset(
                (row as f32 * (ROW + spacing) - body.height() / 2.0).max(0.0),
            );
        }
        area.show_rows(ui, ROW, rows, |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for row in range {
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                let fill = if selected == Some(row) {
                    SELECTION
                } else if response.hovered() {
                    hex(0x1a2a33)
                } else if alternate && row % 2 == 1 {
                    TABLE_ALT
                } else {
                    TABLE_BG
                };
                let p = ui.painter();
                p.rect_filled(rect, 0.0, fill);
                p.line_segment(
                    [rect.left_bottom(), rect.right_bottom()],
                    Stroke::new(1.0, TABLE_GRID),
                );
                let cells: Vec<Rect> = splits(rect.min.x)
                    .iter()
                    .map(|c| {
                        Rect::from_min_max(
                            pos2(c.min.x, rect.min.y),
                            pos2(c.max.x.min(rect.max.x), rect.max.y),
                        )
                    })
                    .collect();
                for c in &cells[..cells.len() - 1] {
                    p.line_segment(
                        [c.right_top(), c.right_bottom()],
                        Stroke::new(1.0, TABLE_GRID),
                    );
                }
                paint_row(p, row, &cells, &response);
                if response.clicked() {
                    clicked = Some(row);
                }
            }
        });
    });
    clicked
}

fn tab_button(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let font = if selected { bold(12.0) } else { semibold(12.0) };
    let text_width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE)
        .size()
        .x;
    let (rect, response) = ui.allocate_exact_size(vec2(text_width + 32.0, 30.0), Sense::click());
    let fill = if selected {
        hex(0x283037)
    } else if response.hovered() {
        hex(0x232930)
    } else {
        hex(0x1e2328)
    };
    let color = if selected {
        NEON
    } else if response.hovered() {
        hex(0xcbd5e1)
    } else {
        MUTED
    };
    let p = ui.painter();
    p.rect(
        rect,
        egui::CornerRadius {
            nw: 6,
            ne: 6,
            sw: 0,
            se: 0,
        },
        fill,
        Stroke::new(1.0, BORDER),
        StrokeKind::Inside,
    );
    if selected {
        p.line_segment(
            [
                rect.left_bottom() + vec2(1.0, -1.0),
                rect.right_bottom() + vec2(-1.0, -1.0),
            ],
            Stroke::new(2.0, NEON),
        );
    }
    p.text(rect.center(), Align2::CENTER_CENTER, label, font, color);
    response
}

fn back_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let font = semibold(11.0);
    let width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE)
        .size()
        .x
        + 22.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::click());
    let look = theme::ButtonLook {
        hovered: response.hovered(),
        pressed: response.is_pointer_button_down_on(),
        enabled: true,
        active: false,
    };
    theme::paint_button(ui.painter(), rect, &look, 4.0);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        if response.hovered() { NEON } else { CYAN },
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_info_uses_real_endpoints_preserves_descriptions_and_does_not_wire_nc() {
        let mut board = Board::new("fixture", "fixture");
        for (part, number, net_name) in [
            ("PR217", "2", "GND"),
            ("PR302", "2", "GND"),
            ("UH1", "161", "GND"),
            ("UH1", "191", "GND"),
            ("U9", "A1", "CLK"),
            ("J1", "2", "NC"),
            ("J1", "4", "NC"),
        ] {
            let mut pin = Pin::new(part, number, 0.0, 0.0);
            pin.net_name = net_name.into();
            board.add_pin(pin);
        }
        board.parts.get_mut("PR217").unwrap().value = "0 Ohm".into();
        let mut samples = NetExamples::default();
        let net = &board.nets["GND"];
        samples.prepare(&board, net);
        let (label, tip) = samples.row_info(&board, net, 3, Some(3));
        assert_eq!(label, "↔ PR217.2, PR302.2, …");
        assert!(tip.contains("UH1.191") && tip.contains("GND"));
        let (label, _) = samples.row_info(&board, net, 2, Some(3));
        assert!(label.starts_with("↔ UH1.191"));
        let (label, tip) = samples.row_info(&board, net, 0, Some(3));
        assert_eq!(label, "0 Ohm");
        assert!(tip.contains("UH1.191") && !tip.contains("U9.A1"));
        let net = &board.nets["CLK"];
        samples.prepare(&board, net);
        assert_eq!(
            samples.row_info(&board, net, 4, Some(4)).0,
            "CLK · single pin"
        );
        let net = &board.nets["NC"];
        samples.prepare(&board, net);
        let (label, tip) = samples.row_info(&board, net, 5, Some(6));
        assert_eq!(label, "NC · no connect");
        assert!(!tip.contains("J1.4"));
    }

    #[test]
    fn only_a_real_pin_pick_automatically_enters_its_net() {
        use boardviewer::models::Pin;

        let mut board = Board::new("sample", "sample");
        for (part, number, name) in [
            ("UX3", "1", "CLK"),
            ("UX3", "2", "DATA"),
            ("UX3", "3", ""),
            ("R1", "1", "DATA"),
        ] {
            let mut pin = Pin::new(part, number, 0.0, 0.0);
            pin.net_name = name.to_owned();
            board.add_pin(pin);
        }
        let doc = Document::prepare(board);
        let mut side = SidePanel::new(&doc);
        side.show_part_pins(&doc, Some("UX3"), None);
        assert_eq!(side.page, Page::PartDetail);
        side.follow_pin(&doc, Some("UX3"), Some(1));
        assert_eq!(side.page, Page::NetDetail);
        assert_eq!(side.current_net.as_deref(), Some("DATA"));
        assert_eq!(
            doc.board.nets["DATA"].pins[side.selected_net_pin_row.unwrap()],
            1
        );
        side.follow_pin(&doc, Some("R1"), Some(3));
        assert_eq!(side.selected_net_pin_row, Some(1));
        side.follow_pin(&doc, Some("UX3"), Some(2));
        assert_eq!(side.page, Page::PartDetail);
        assert_eq!(side.current_net, None);
        side.follow_pin(&doc, None, None);
        assert_eq!(side.page, Page::Tabs);
    }

    #[test]
    fn contextual_tabs_count_the_whole_net_and_restore_the_exact_pin() {
        use boardviewer::models::{Layer, Pin};
        let mut board = Board::new("test", "test");
        for i in 0..691 {
            let owner = if i < 689 {
                format!("R{i}")
            } else {
                "PU17".to_owned()
            };
            let mut pin = Pin::new(&owner, if i < 689 { "1" } else { "2" }, i as f64, 0.0);
            pin.net_name = "NC".into();
            pin.layer = if i % 2 == 0 {
                Layer::Top
            } else {
                Layer::Bottom
            };
            board.add_pin(pin);
        }
        board.add_pin(Pin::new("NO_NET", "A1", 0.0, 0.0));
        let doc = Document::prepare(board);
        let mut side = SidePanel::new(&doc);
        side.show_part_pins(&doc, Some("PU17"), Some(689));
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let frame = |side: &mut SidePanel, events| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(340.0, 550.0))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| side.show(ui, &doc));
            output.textures_delta.clear();
            output
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    egui::Shape::Text(t) => {
                        Some((t.galley.job.text.clone(), t.visual_bounding_rect().center()))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let click_label = |side: &mut SidePanel, label: &str| {
            let shapes = frame(side, vec![]);
            let point = shapes
                .iter()
                .find(|(text, _)| text == label)
                .expect(label)
                .1;
            let button = |pressed| egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(side, vec![egui::Event::PointerMoved(point)]);
            frame(side, vec![button(true)]);
            frame(side, vec![button(false)]);
        };
        click_label(&mut side, "Net (691)");
        assert_eq!(side.page, Page::NetDetail);
        assert_eq!(side.selected_net_pin_row, Some(689));
        assert_eq!(side.take_events(), vec![PanelEvent::PinSelected(689)]);
        let visible = frame(&mut side, vec![]);
        assert!(
            visible.iter().any(|(text, _)| text == "PU17"),
            "must scroll past row 250"
        );
        assert!(
            visible.len() < 200,
            "must paint only visible rows, not all 691 pins"
        );
        side.follow_pin(&doc, Some("PU17"), Some(690));
        assert_eq!(side.page, Page::NetDetail);
        assert_eq!(side.selected_net_pin_row, Some(690));
        click_label(&mut side, "Part");
        assert_eq!(side.page, Page::PartDetail);
        assert_eq!(
            side.part_pin(),
            Some(690),
            "duplicate pin numbers must not change the selected pin"
        );
        side.show_part_pins(&doc, Some("NO_NET"), None);
        click_label(&mut side, "Net (0)");
        assert_eq!(side.page, Page::PartDetail);
        assert!(side.take_events().is_empty());
    }

    #[test]
    fn pin_sort_matches_python_key() {
        let mut pins = vec!["B2", "10", "A10", "2", "A2", "GND", "1"];
        pins.sort_by_key(|p| pin_sort_key(p));
        assert_eq!(pins, ["1", "2", "10", "A2", "A10", "B2", "GND"]);
    }
}
