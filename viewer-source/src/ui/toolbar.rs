//! Port of `app/ui/toolbar.py` (BoardToolBar).
use super::icons::{self, Icon};
use super::theme::{self, CYAN, INPUT_BG, INPUT_BORDER, NEON, TEAL, bold, hex};
use boardviewer::models::Layer;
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
}

/// An editable combo box with a contains / case-insensitive completer.
#[derive(Default)]
pub struct SearchCombo {
    pub text: String,
    popup: Option<PopupKind>,
}

#[derive(Clone, Copy, PartialEq)]
enum PopupKind {
    Completer,
    List,
}

impl SearchCombo {
    /// Empty the box and close its list.
    pub fn clear(&mut self) {
        self.text.clear();
        self.popup = None;
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        placeholder: &str,
        items: &[String],
        enabled: bool,
    ) -> Option<String> {
        let (rect, _) = ui.allocate_exact_size(vec2(180.0, 27.0), Sense::hover());
        let arrow = Rect::from_min_max(pos2(rect.max.x - 21.0, rect.min.y), rect.max);
        let edit_rect = Rect::from_min_max(
            rect.min + vec2(8.0, 0.0),
            pos2(arrow.min.x - 4.0, rect.max.y),
        );
        let mut result = None;
        // Reserve the background slot first so the frame is painted *under* the
        // text edit; painting it afterwards hid the typed text and the hint.
        let background = ui.painter().add(egui::Shape::Noop);
        let edit = ui.put(
            edit_rect,
            TextEdit::singleline(&mut self.text)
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
        if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.popup = None;
            let text = self.text.trim();
            if !text.is_empty() {
                result = Some(text.to_owned());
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
            let query = self.text.trim().to_lowercase();
            let matches: Vec<&String> = match kind {
                PopupKind::List => items.iter().collect(),
                PopupKind::Completer => items
                    .iter()
                    .filter(|n| n.to_lowercase().contains(&query))
                    .collect(),
            };
            if matches.is_empty() || !enabled {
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
                            ui.set_width(rect.width() - 10.0);
                            let row = 22.0;
                            egui::ScrollArea::vertical()
                                .max_height(row * 10.0)
                                .show_rows(ui, row, matches.len(), |ui, range| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    for index in range {
                                        let (r, response) = ui.allocate_exact_size(
                                            vec2(ui.available_width(), row),
                                            Sense::click(),
                                        );
                                        if response.hovered() {
                                            ui.painter().rect_filled(r, 2.0, theme::SELECTION);
                                        }
                                        let color = if response.hovered() {
                                            NEON
                                        } else {
                                            theme::TEXT_BRIGHT
                                        };
                                        ui.painter().text(
                                            r.left_center() + vec2(6.0, 0.0),
                                            Align2::LEFT_CENTER,
                                            matches[index],
                                            theme::regular(12.0),
                                            color,
                                        );
                                        if response.clicked() {
                                            result = Some(matches[index].clone());
                                        }
                                    }
                                });
                        });
                });
                if result.is_some() {
                    self.text = result.clone().unwrap_or_default();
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
            open_icon,
        }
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
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(inner)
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
                ui.label(egui::RichText::new(" Parts: ").font(bold(11.0)).color(CYAN));
                if let Some(text) = self.parts.show(
                    ui,
                    "toolbar-parts",
                    "Search part (e.g. PR5701)",
                    part_names,
                    active,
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
                if let Some(text) = self.nets.show(
                    ui,
                    "toolbar-nets",
                    "Search net (e.g. GND)",
                    net_names,
                    active,
                ) {
                    actions.push(ToolbarAction::NetSearched(text));
                }
            },
        );
        actions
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
            picked = combo.show(ui, "test-combo", "Search", items, true);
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
