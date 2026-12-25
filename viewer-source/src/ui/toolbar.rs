//! Port of `app/ui/toolbar.py` (BoardToolBar).
use super::icons::{self, Icon};
use super::theme::{self, CYAN, INPUT_BG, INPUT_BORDER, NEON, TEAL, bold, hex};
use boardviewer::models::{Board, Layer, PinId};
use eframe::egui::{
    self, Align2, Color32, Id, Rect, Sense, Stroke, StrokeKind, TextEdit, TextureHandle, Vec2,
    pos2, vec2,
};

#[derive(Debug, Clone, PartialEq)]
pub enum ToolbarAction {
    Open,
    RotateCcw,
    RotateCw,
    ZoomOut,
    ZoomFit,
    ZoomIn,
    WireFilter(bool, bool),
    Layer(Layer),
    FlipHorizontal,
    FlipVertical,
    PartSearched(String),
    NetSearched(String),
    PinPicked(PinId),
}

struct PinRow {
    id: PinId,
    label: String,
}

struct PartMenu {
    part: String,
    rows: Vec<PinRow>,
    default_pin: Option<PinId>,
    shown_pin: Option<PinId>,
}

enum Pick {
    Name(String),
    Pin(PinId),
}

/// An editable combo box with a contains / case-insensitive completer.
#[derive(Default)]
pub struct SearchCombo {
    pub text: String,
    popup: Option<PopupKind>,
    menu_range: Option<egui::text::CCursorRange>,
}

#[derive(Clone, Copy, PartialEq)]
enum PopupKind {
    Completer,
    List,
}

/// Called only while a clipboard menu is visible. Keep no clipboard content:
/// a Unicode text handle containing only its terminating NUL isn't pasteable.
fn clipboard_has_text(ctx: &egui::Context) -> bool {
    use windows_sys::Win32::System::{
        DataExchange::{
            CloseClipboard, GetClipboardData, GetClipboardSequenceNumber,
            IsClipboardFormatAvailable, OpenClipboard,
        },
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    };
    const CF_UNICODETEXT: u32 = 13;
    let cache = Id::new("toolbar-clipboard-availability");
    let sequence = unsafe { GetClipboardSequenceNumber() };
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
    if sequence != 0
        && let Some((saved, available)) = ctx.data(|d| d.get_temp::<(u32, bool)>(cache))
        && saved == sequence
    {
        return available;
    }

    let available = unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            false
        } else {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return false;
            } // busy; retry next frame
            let data = GetClipboardData(CF_UNICODETEXT);
            let value = if data.is_null() || GlobalSize(data) < 2 {
                None
            } else {
                let ptr = GlobalLock(data).cast::<u16>();
                if ptr.is_null() {
                    None
                } else {
                    let nonempty = ptr.read_unaligned() != 0;
                    GlobalUnlock(data);
                    Some(nonempty)
                }
            };
            CloseClipboard();
            let Some(nonempty) = value else {
                return false;
            };
            nonempty
        }
    };
    ctx.data_mut(|d| d.insert_temp(cache, (sequence, available)));
    available
}

impl SearchCombo {
    /// Empty the box and close its list.
    pub fn clear(&mut self) {
        self.text.clear();
        self.popup = None;
        self.menu_range = None;
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        placeholder: &str,
        items: &[String],
        enabled: bool,
        part_menu: Option<&PartMenu>,
        paste_available: impl FnOnce(&egui::Context) -> bool,
    ) -> Option<Pick> {
        let (rect, _) = ui.allocate_exact_size(vec2(180.0, 27.0), Sense::hover());
        let arrow = Rect::from_min_max(pos2(rect.max.x - 21.0, rect.min.y), rect.max);
        let edit_rect = Rect::from_min_max(
            rect.min + vec2(8.0, 0.0),
            pos2(arrow.min.x - 4.0, rect.max.y),
        );
        let mut result = None;
        let edit_id = Id::new((id, "text"));
        // TextEdit moves its caret even on a secondary press. Preserve an
        // existing selection so opening the clipboard menu doesn't erase it.
        if enabled
            && ui.rect_contains_pointer(edit_rect)
            && ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary))
        {
            self.popup = None;
            self.menu_range = TextEdit::load_state(ui.ctx(), edit_id)
                .filter(|_| ui.memory(|m| m.has_focus(edit_id)))
                .and_then(|s| s.cursor.char_range())
                .filter(|r| !r.is_empty());
        }
        // Reserve the background slot first so the frame is painted *under* the
        // text edit; painting it afterwards hid the typed text and the hint.
        let background = ui.painter().add(egui::Shape::Noop);
        let edit = ui.put(
            edit_rect,
            TextEdit::singleline(&mut self.text)
                .id(edit_id)
                .frame(egui::Frame::NONE)
                .hint_text(placeholder)
                .text_color(Color32::WHITE)
                .vertical_align(egui::Align::Center)
                .interactive(enabled),
        );
        let arrow_response = ui.interact(
            arrow,
            Id::new((id, "arrow")),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let hovered = enabled && (edit.hovered() || arrow_response.hovered());
        let border = if edit.has_focus() {
            NEON
        } else if hovered {
            TEAL
        } else {
            INPUT_BORDER
        };
        let painter = ui.painter();
        painter.set(
            background,
            egui::epaint::RectShape::new(
                rect,
                6.0,
                if enabled { INPUT_BG } else { hex(0x121417) },
                Stroke::new(1.0, border),
                StrokeKind::Inside,
            ),
        );
        painter.line_segment(
            [arrow.left_top(), arrow.left_bottom()],
            Stroke::new(1.0, INPUT_BORDER),
        );
        if edit.changed() {
            self.popup = (!self.text.trim().is_empty()).then_some(PopupKind::Completer);
        }
        if enabled {
            if edit.secondary_clicked() {
                self.popup = None;
                if self.menu_range.is_none() {
                    self.menu_range =
                        TextEdit::load_state(ui.ctx(), edit_id).and_then(|s| s.cursor.char_range());
                }
            }
            edit.context_menu(|menu| {
                menu.set_min_width(95.0);
                if menu
                    .add_enabled(!self.text.is_empty(), egui::Button::new("Copy"))
                    .clicked()
                {
                    let copied = self
                        .menu_range
                        .filter(|r| !r.is_empty())
                        .map_or(self.text.as_str(), |r| r.slice_str(&self.text));
                    menu.ctx().copy_text(copied.to_owned());
                    menu.close();
                }
                if menu
                    .add_enabled(paste_available(menu.ctx()), egui::Button::new("Paste"))
                    .on_disabled_hover_text("No text to paste")
                    .clicked()
                {
                    menu.close();
                    edit.request_focus();
                    let mut state = TextEdit::load_state(menu.ctx(), edit_id).unwrap_or_default();
                    state.cursor.set_char_range(self.menu_range);
                    state.store(menu.ctx(), edit_id);
                    // Use the same native clipboard and editing/undo path as Ctrl+V.
                    menu.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                }
            });
        }
        if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.popup = None;
            let text = self.text.trim();
            if !text.is_empty() {
                result = Some(Pick::Name(text.to_owned()));
            }
        }
        if arrow_response.clicked() {
            self.popup = if self.popup == Some(PopupKind::List) {
                None
            } else {
                Some(PopupKind::List)
            };
        }
        if let Some(kind) = self.popup {
            // Only the arrow is contextual. Typing always searches all board nets.
            let menu = part_menu.filter(|_| kind == PopupKind::List);
            let query = self.text.trim().to_lowercase();
            let matches: Vec<&String> = match kind {
                PopupKind::List if menu.is_some() => Vec::new(),
                PopupKind::List => items.iter().collect(),
                PopupKind::Completer => items
                    .iter()
                    .filter(|n| n.to_lowercase().contains(&query))
                    .collect(),
            };
            let count = menu.map_or(matches.len(), |m| m.rows.len());
            if (menu.is_none() && count == 0) || !enabled {
                self.popup = None;
            } else {
                let area = egui::Area::new(Id::new((id, "popup")))
                    .order(egui::Order::Foreground)
                    .fixed_pos(rect.left_bottom() + vec2(0.0, 1.0));
                let shown = area.show(ui.ctx(), |ui| {
                    egui::Frame::NONE
                        .fill(theme::DIALOG)
                        .stroke(Stroke::new(1.0, TEAL))
                        .inner_margin(4)
                        .show(ui, |ui| {
                            ui.set_width(if menu.is_some() {
                                245.0
                            } else {
                                rect.width() - 10.0
                            });
                            if let Some(m) = menu {
                                ui.label(
                                    egui::RichText::new(format!("{} · {} pins", m.part, count))
                                        .font(bold(12.0))
                                        .color(CYAN),
                                );
                                ui.separator();
                                if count == 0 {
                                    ui.label("No pins listed");
                                }
                            }
                            let row = 22.0;
                            egui::ScrollArea::vertical()
                                .max_height(row * 10.0)
                                .id_salt((id, menu.map(|m| m.part.as_str())))
                                .show_rows(ui, row, count, |ui, range| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    for index in range {
                                        let (r, response) = ui.allocate_exact_size(
                                            vec2(ui.available_width(), row),
                                            Sense::click(),
                                        );
                                        let pin = menu.map(|m| &m.rows[index]);
                                        let label = pin.map_or_else(
                                            || matches[index].as_str(),
                                            |p| p.label.as_str(),
                                        );
                                        if response.hovered()
                                            || pin.is_some_and(|p| {
                                                menu.and_then(|m| m.shown_pin) == Some(p.id)
                                            })
                                        {
                                            ui.painter().rect_filled(r, 2.0, theme::SELECTION);
                                        }
                                        let color = if response.hovered() {
                                            NEON
                                        } else {
                                            theme::TEXT_BRIGHT
                                        };
                                        ui.painter_at(r).text(
                                            r.left_center() + vec2(6.0, 0.0),
                                            Align2::LEFT_CENTER,
                                            label,
                                            theme::regular(12.0),
                                            color,
                                        );
                                        if response.on_hover_text(label).clicked() {
                                            result = Some(pin.map_or_else(
                                                || Pick::Name(label.to_owned()),
                                                |p| Pick::Pin(p.id),
                                            ));
                                        }
                                    }
                                });
                        });
                });
                if result.is_some() {
                    if let Some(Pick::Name(name)) = &result {
                        self.text.clone_from(name);
                    }
                    self.popup = None;
                } else if ui.input(|i| i.pointer.any_pressed()) {
                    // `hovered()` is only true for the top-most widget, so a press on
                    // a row would count as "outside" the popup and close it before the
                    // click registered. Test the pointer against the areas instead.
                    let pointer = ui.input(|i| i.pointer.interact_pos());
                    let inside = pointer
                        .is_some_and(|p| shown.response.rect.contains(p) || rect.contains(p));
                    if !inside {
                        self.popup = None;
                    }
                }
            }
        }
        let arrow_color = if enabled {
            theme::TEXT
        } else {
            theme::DISABLED_TEXT
        };
        let c = arrow.center();
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                c + vec2(-4.0, -2.0),
                c + vec2(4.0, -2.0),
                c + vec2(0.0, 3.0),
            ],
            arrow_color,
            Stroke::NONE,
        ));
        result
    }
}

pub struct Toolbar {
    pub tview_on: bool,
    pub bview_on: bool,
    pub parts: SearchCombo,
    pub nets: SearchCombo,
    part_menu: Option<PartMenu>,
    open_icon: Option<TextureHandle>,
}

impl Toolbar {
    pub fn new(ctx: &egui::Context) -> Self {
        let open_icon = image::load_from_memory(include_bytes!("../../assets/icon_open.png"))
            .ok()
            .map(|img| {
                let rgba = img.into_rgba8();
                let size = [rgba.width() as usize, rgba.height() as usize];
                ctx.load_texture(
                    "icon-open",
                    egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()),
                    egui::TextureOptions::LINEAR,
                )
            });
        Self {
            tview_on: true,
            bview_on: true,
            parts: SearchCombo::default(),
            nets: SearchCombo::default(),
            part_menu: None,
            open_icon,
        }
    }

    pub fn clear_selection(&mut self) {
        self.parts.clear();
        self.nets.clear();
        self.part_menu = None;
    }

    pub fn show_pin_list(&mut self) {
        if self.part_menu.is_some() {
            self.nets.popup = Some(PopupKind::List);
        }
    }

    pub fn show_part(&mut self, board: &Board, name: Option<&str>, selected: Option<PinId>) {
        let Some(part) = name.and_then(|name| board.parts.get(name)) else {
            self.clear_selection();
            if let Some(pin) = selected.and_then(|id| board.pins.get(id)) {
                self.nets.text.clone_from(&pin.net_name);
            }
            return;
        };
        self.parts.popup = None;
        self.nets.popup = None;
        self.parts.text.clone_from(&part.name);
        if self.part_menu.as_ref().is_none_or(|m| m.part != part.name) {
            let mut ids = part.pins.clone();
            ids.sort_by_cached_key(|&id| {
                super::side_panel::pin_sort_key(&board.pins[id].pin_number)
            });
            let default_pin = super::side_panel::default_part_pin(board, &ids);
            let rows = ids
                .into_iter()
                .map(|id| {
                    let pin = &board.pins[id];
                    let number = if pin.pin_number.is_empty() {
                        "—"
                    } else {
                        &pin.pin_number
                    };
                    let net = if pin.net_name.is_empty() {
                        "(no net)"
                    } else {
                        &pin.net_name
                    };
                    PinRow {
                        id,
                        label: format!("Pin {number}  —  {net}"),
                    }
                })
                .collect();
            self.part_menu = Some(PartMenu {
                part: part.name.clone(),
                rows,
                default_pin,
                shown_pin: None,
            });
        }
        let menu = self.part_menu.as_mut().unwrap();
        menu.shown_pin = selected.or(menu.default_pin);
        self.nets.text = menu
            .shown_pin
            .map(|id| board.pins[id].net_name.as_str())
            .map(|net| if net.is_empty() { "(no net)" } else { net })
            .unwrap_or_default()
            .into();
    }

    /// `active` mirrors `set_board_active`; `layer` is the current canvas side.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        active: bool,
        layer: Layer,
        zoom_percent: Option<f64>,
        part_names: &[String],
        net_names: &[String],
    ) -> Vec<ToolbarAction> {
        let mut actions = Vec::new();
        let rect = ui.max_rect();
        theme::gradient_rect(
            ui.painter(),
            rect,
            0.0,
            &[(0.0, hex(0x1a1e22)), (1.0, hex(0x15181b))],
            false,
        );
        ui.painter().line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            Stroke::new(1.0, hex(0x282f37)),
        );
        let inner = rect.shrink2(vec2(8.0, 5.0));
        let two_rows = rect.height() > 65.0;
        let tools_row = if two_rows {
            Rect::from_min_max(inner.min, pos2(inner.right(), inner.top() + 40.0))
        } else {
            inner
        };
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(tools_row)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.set_clip_rect(inner.expand(2.0));
                ui.spacing_mut().item_spacing.x = 5.0;
                if self
                    .icon_button(ui, None, true, "Open Board File (Ctrl+O)", true)
                    .clicked()
                {
                    actions.push(ToolbarAction::Open);
                }
                separator(ui);
                for (icon, tip, action) in [
                    (
                        Icon::RotateCcw,
                        "Rotate the board 90° anticlockwise (,) [BoardViewer]",
                        ToolbarAction::RotateCcw,
                    ),
                    (
                        Icon::RotateCw,
                        "Rotate the board 90° clockwise (R) [BoardViewer]",
                        ToolbarAction::RotateCw,
                    ),
                    (Icon::ZoomOut, "Zoom Out (-)", ToolbarAction::ZoomOut),
                    (
                        Icon::ZoomFit,
                        "Zoom to Fit window (F)",
                        ToolbarAction::ZoomFit,
                    ),
                    (Icon::ZoomIn, "Zoom In (+)", ToolbarAction::ZoomIn),
                ] {
                    if self
                        .icon_button(ui, Some(icon), active, tip, false)
                        .clicked()
                    {
                        actions.push(action);
                    }
                }
                // Current board zoom (100 % = whole board fits the window).
                let (label, _) = ui.allocate_exact_size(vec2(58.0, 27.0), egui::Sense::hover());
                let percent = zoom_percent.map_or("—".to_owned(), |p| format!("{p:.0}%"));
                ui.painter().text(
                    label.center(),
                    egui::Align2::CENTER_CENTER,
                    percent,
                    bold(12.0),
                    if active {
                        theme::CYAN
                    } else {
                        theme::DISABLED_TEXT
                    },
                );
                separator(ui);
                ui.add_space(4.0);
                if theme::text_button(ui, "Tview", vec2(62.0, 27.0), self.tview_on, active)
                    .on_hover_text("Show Top-layer connection wires (toggle)")
                    .clicked()
                {
                    self.tview_on = !self.tview_on;
                    actions.push(ToolbarAction::WireFilter(self.tview_on, self.bview_on));
                }
                ui.spacing_mut().item_spacing.x = 4.0;
                if theme::text_button(ui, "Bview", vec2(62.0, 27.0), self.bview_on, active)
                    .on_hover_text("Show Bottom-layer connection wires (toggle)")
                    .clicked()
                {
                    self.bview_on = !self.bview_on;
                    actions.push(ToolbarAction::WireFilter(self.tview_on, self.bview_on));
                }
                ui.add_space(4.0);
                separator(ui);
                ui.add_space(4.0);
                if theme::text_button(ui, "Top", vec2(46.0, 27.0), layer == Layer::Top, active)
                    .clicked()
                {
                    actions.push(ToolbarAction::Layer(Layer::Top));
                }
                if theme::text_button(
                    ui,
                    "Bottom",
                    vec2(66.0, 27.0),
                    layer == Layer::Bottom,
                    active,
                )
                .clicked()
                {
                    actions.push(ToolbarAction::Layer(Layer::Bottom));
                }
                if theme::text_button(ui, "Flip H", vec2(56.0, 27.0), false, active)
                    .on_hover_text("Flip Board Horizontally (H)")
                    .clicked()
                {
                    actions.push(ToolbarAction::FlipHorizontal);
                }
                if theme::text_button(ui, "Flip V", vec2(56.0, 27.0), false, active)
                    .on_hover_text("Flip Board Vertically (V)")
                    .clicked()
                {
                    actions.push(ToolbarAction::FlipVertical);
                }
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.add_space(4.0);
                separator(ui);
                if !two_rows {
                    self.search_fields(ui, active, part_names, net_names, &mut actions);
                }
            },
        );
        if two_rows {
            let row = Rect::from_min_max(pos2(inner.left(), inner.top() + 43.0), inner.max);
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(row)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    self.search_fields(ui, active, part_names, net_names, &mut actions);
                },
            );
        }
        actions
    }

    pub fn height(width: f32) -> f32 {
        if width < 1260.0 { 92.0 } else { 52.0 }
    }

    fn search_fields(
        &mut self,
        ui: &mut egui::Ui,
        active: bool,
        part_names: &[String],
        net_names: &[String],
        actions: &mut Vec<ToolbarAction>,
    ) {
        ui.label(egui::RichText::new(" Parts: ").font(bold(11.0)).color(CYAN));
        if let Some(Pick::Name(text)) = self.parts.show(
            ui,
            "toolbar-parts",
            "Search part (e.g. PR5701)",
            part_names,
            active,
            None,
            clipboard_has_text,
        ) {
            actions.push(ToolbarAction::PartSearched(text));
        }
        if self
            .icon_button(ui, Some(Icon::Search), active, "Inspect Part", false)
            .clicked()
        {
            let text = self.parts.text.trim().to_owned();
            if !text.is_empty() {
                actions.push(ToolbarAction::PartSearched(text));
            }
        }
        separator(ui);
        ui.label(egui::RichText::new(" Nets: ").font(bold(11.0)).color(CYAN));
        if let Some(pick) = self.nets.show(
            ui,
            "toolbar-nets",
            "Search net (e.g. GND)",
            net_names,
            active,
            self.part_menu.as_ref(),
            clipboard_has_text,
        ) {
            actions.push(match pick {
                Pick::Name(text) => ToolbarAction::NetSearched(text),
                Pick::Pin(id) => ToolbarAction::PinPicked(id),
            });
        }
    }

    fn icon_button(
        &self,
        ui: &mut egui::Ui,
        icon: Option<Icon>,
        enabled: bool,
        tip: &str,
        open: bool,
    ) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(
            Vec2::splat(40.0),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let look = theme::ButtonLook {
            hovered: enabled && response.hovered(),
            pressed: enabled && response.is_pointer_button_down_on(),
            enabled,
            active: false,
        };
        theme::paint_button(ui.painter(), rect, &look, 6.0);
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(24.0));
        match icon {
            Some(icon) => icons::paint(ui.painter(), icon_rect, icon, !enabled),
            None if open => {
                if let Some(texture) = &self.open_icon {
                    ui.painter().image(
                        texture.id(),
                        icon_rect,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
            }
            None => {}
        }
        if enabled {
            response.on_hover_text(tip)
        } else {
            response
        }
    }
}

fn separator(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(13.0, 30.0), Sense::hover());
    ui.painter().line_segment(
        [
            pos2(rect.center().x, rect.min.y + 2.0),
            pos2(rect.center().x, rect.max.y - 2.0),
        ],
        Stroke::new(1.0, theme::BORDER),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_clipboard_menu_targets_each_field_and_preserves_selection() {
        use egui::text::{CCursor, CCursorRange};

        for (target, from) in [(0, "U5"), (1, "V5")] {
            let ctx = egui::Context::default();
            let mut fields = [SearchCombo::default(), SearchCombo::default()];
            fields[0].text = "αU5β".into();
            fields[1].text = "αV5β".into();
            let other = fields[1 - target].text.clone();
            let names = ["toolbar-parts", "toolbar-nets"];
            let items = vec!["αGNDβ".to_owned()];
            // Model an initially empty system clipboard; no test reads or
            // modifies the Windows user's real clipboard.
            let clipboard_ready = std::cell::Cell::new(false);
            let mut frame = |events: Vec<egui::Event>| {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(650.0, 360.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.horizontal(|ui| {
                            for (i, combo) in fields.iter_mut().enumerate() {
                                combo.show(ui, names[i], "Search", &items, true, None, |_| {
                                    clipboard_ready.get()
                                });
                            }
                        });
                    },
                );
                out.textures_delta.clear();
                out
            };
            frame(vec![]);
            frame(vec![]);
            let edit_id = Id::new((names[target], "text"));
            let point = ctx.read_response(edit_id).unwrap().rect.center();
            let pointer = |pos, button, pressed| egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            for (command, available) in [("Paste", false), ("Copy", false), ("Paste", true)] {
                clipboard_ready.set(false);
                ctx.memory_mut(|m| m.request_focus(edit_id));
                let mut state = TextEdit::load_state(&ctx, edit_id).unwrap();
                state
                    .cursor
                    .set_char_range(Some(CCursorRange::two(CCursor::new(1), CCursor::new(3))));
                state.store(&ctx, edit_id);
                frame(vec![egui::Event::PointerMoved(point)]);
                frame(vec![pointer(point, egui::PointerButton::Secondary, true)]);
                frame(vec![pointer(point, egui::PointerButton::Secondary, false)]);
                // Text can be copied by a different app while the menu is open.
                clipboard_ready.set(available);
                let menu = frame(vec![]);
                let at = menu
                    .shapes
                    .into_iter()
                    .find_map(|s| match s.shape {
                        egui::Shape::Text(t) if t.galley.job.text == command => {
                            Some(t.visual_bounding_rect().center())
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| {
                        panic!(
                            "{command} missing for {} at {point:?}: {:?}",
                            names[target],
                            ctx.read_response(edit_id)
                        )
                    });
                frame(vec![egui::Event::PointerMoved(at)]);
                frame(vec![pointer(at, egui::PointerButton::Primary, true)]);
                let reply = frame(vec![pointer(at, egui::PointerButton::Primary, false)]);
                if command == "Copy" {
                    assert!(
                        reply.platform_output.commands.iter().any(
                            |c| matches!(c, egui::OutputCommand::CopyText(text) if text == from)
                        )
                    );
                } else {
                    assert_eq!(
                        reply.viewport_output[&egui::ViewportId::ROOT]
                            .commands
                            .iter()
                            .any(|c| matches!(c, egui::ViewportCommand::RequestPaste)),
                        available
                    );
                    if available {
                        frame(vec![egui::Event::Paste("GND".into())]);
                    } else {
                        // Dismiss a still-open disabled menu before the next operation.
                        egui::Popup::close_all(&ctx);
                        frame(vec![]);
                    }
                }
            }
            assert_eq!(fields[target].text, "αGNDβ");
            assert!(fields[target].popup == Some(PopupKind::Completer));
            assert_eq!(fields[1 - target].text, other);
        }
    }

    #[test]
    fn part_menu_preserves_repeated_nets_and_pin_names_in_natural_order() {
        use boardviewer::document::Document;
        use std::path::Path;
        let doc = Document::open(Path::new("samples/test_sample.bdv")).unwrap();
        let mut board = doc.board;
        let ids = board.parts["U1"].pins.clone();
        for (&id, (number, net)) in
            ids.iter()
                .zip([("10", "GND"), ("1", "VCC"), ("2", "GND"), ("A1", "")])
        {
            board.pins[id].pin_number = number.into();
            board.pins[id].net_name = net.into();
        }
        let ctx = egui::Context::default();
        let mut toolbar = Toolbar::new(&ctx);
        toolbar.show_part(&board, Some("U1"), None);
        assert_eq!((&*toolbar.parts.text, &*toolbar.nets.text), ("U1", "VCC"));
        let menu = toolbar.part_menu.as_ref().unwrap();
        assert_eq!(
            menu.rows.iter().map(|p| p.id).collect::<Vec<_>>(),
            [ids[1], ids[2], ids[0], ids[3]]
        );
        assert_eq!(menu.rows.last().unwrap().label, "Pin A1  —  (no net)");
        toolbar.show_part(&board, Some("U1"), Some(ids[3]));
        assert_eq!(toolbar.nets.text, "(no net)");
        toolbar.clear_selection();
        assert!(toolbar.part_menu.is_none() && toolbar.nets.text.is_empty());
    }

    fn run_frame(
        ctx: &egui::Context,
        combo: &mut SearchCombo,
        items: &[String],
        events: Vec<egui::Event>,
    ) -> (Option<String>, Rect) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 500.0))),
            events,
            ..Default::default()
        };
        let mut picked = None;
        let mut field = Rect::NOTHING;
        let _ = ctx.run_ui(input, |ui| {
            field = ui.available_rect_before_wrap();
            if let Some(Pick::Name(name)) =
                combo.show(ui, "test-combo", "Search", items, true, None, |_| false)
            {
                picked = Some(name);
            }
        });
        (picked, field)
    }

    #[test]
    fn clicking_a_suggestion_returns_it() {
        let ctx = egui::Context::default();
        let items: Vec<String> = ["BARCODE", "C101", "C104", "C105", "R1"]
            .map(String::from)
            .to_vec();
        let mut combo = SearchCombo::default();
        let (_, field) = run_frame(&ctx, &mut combo, &items, vec![]);
        // As if "c" had been typed: the completer lists the matches.
        combo.text = "c".into();
        combo.popup = Some(PopupKind::Completer);
        run_frame(&ctx, &mut combo, &items, vec![]);
        // Third row ("C101" is row 2 after BARCODE) below the 27 px field.
        let row = pos2(
            field.min.x + 40.0,
            field.min.y + 27.0 + 1.0 + 4.0 + 22.0 + 11.0,
        );
        let button = |pressed| egui::Event::PointerButton {
            pos: row,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run_frame(
            &ctx,
            &mut combo,
            &items,
            vec![egui::Event::PointerMoved(row)],
        );
        let (picked, _) = run_frame(&ctx, &mut combo, &items, vec![button(true)]);
        assert_eq!(picked, None);
        assert!(combo.popup.is_some(), "the press must not close the list");
        let (picked, _) = run_frame(&ctx, &mut combo, &items, vec![button(false)]);
        assert_eq!(picked.as_deref(), Some("C101"));
        assert_eq!(combo.text, "C101");
        assert!(combo.popup.is_none());
    }
}
