//! Ports of the Settings, Controls and About dialogs, plus the "Error Opening File" box.
use super::theme::{self, NEON, bold, hex, pt, regular};
use eframe::egui::{self, Align2, Color32, Id, Sense, Stroke, TextureHandle, vec2};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialog {
    Options,
    Controls,
    About,
}

/// Mouse speeds (Options → Mouse), saved in `~/.boardviewer_settings.json`.
/// Each speed is a multiplier: 1.0 is the normal speed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MouseSettings {
    /// How far the PDF moves per wheel notch.
    pub scroll_speed: f32,
    /// How fast dragging moves the board / PDF (hand tool).
    pub drag_speed: f32,
    /// How much one wheel notch zooms the board (and Ctrl+wheel the PDF).
    pub zoom_speed: f32,
    /// Glide the PDF smoothly instead of jumping per notch.
    pub smooth_scroll: bool,
}

impl Default for MouseSettings {
    fn default() -> Self {
        Self {
            scroll_speed: 1.0,
            drag_speed: 1.0,
            zoom_speed: 1.0,
            smooth_scroll: true,
        }
    }
}

impl MouseSettings {
    pub const SCROLL_RANGE: std::ops::RangeInclusive<f32> = 0.25..=4.0;
    pub const DRAG_RANGE: std::ops::RangeInclusive<f32> = 0.25..=3.0;
    pub const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.25..=3.0;

    /// Values from an old or hand-edited file are brought back into range.
    pub fn clamped(self) -> Self {
        let fix = |v: f32, range: std::ops::RangeInclusive<f32>, default: f32| {
            if v.is_finite() {
                v.clamp(*range.start(), *range.end())
            } else {
                default
            }
        };
        Self {
            scroll_speed: fix(self.scroll_speed, Self::SCROLL_RANGE, 1.0),
            drag_speed: fix(self.drag_speed, Self::DRAG_RANGE, 1.0),
            zoom_speed: fix(self.zoom_speed, Self::ZOOM_RANGE, 1.0),
            smooth_scroll: self.smooth_scroll,
        }
    }
}

/// State of the Options dialog. The Mouse tab is live; the others are kept as in
/// the Python edition.
pub struct OptionsState {
    tab: usize,
    /// Mouse settings being edited (copied in when the dialog opens).
    pub mouse: MouseSettings,
    /// Set when the user pressed Save.
    pub saved: bool,
    single_instance: bool,
    fullscreen: bool,
    remember_position: bool,
    engine: usize,
    antialias: usize,
    associations: [bool; 5],
}

impl OptionsState {
    /// Open on a given tab (automated checks).
    pub fn set_tab(&mut self, tab: usize) {
        self.tab = tab;
    }
}

impl Default for OptionsState {
    fn default() -> Self {
        Self {
            tab: 0,
            mouse: MouseSettings::default(),
            saved: false,
            single_instance: true,
            fullscreen: false,
            remember_position: true,
            engine: 0,
            antialias: 0,
            associations: [true; 5],
        }
    }
}

fn frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(theme::DIALOG)
        .stroke(Stroke::new(1.0, theme::TEAL))
        .corner_radius(6)
        .inner_margin(12)
}

fn title_bar(ui: &mut egui::Ui, title: &str) -> bool {
    let mut close = false;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(title)
                .font(bold(13.0))
                .color(theme::TEXT_BRIGHT),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            close = ui
                .add(egui::Button::new(egui::RichText::new("✕").color(theme::TEXT)).frame(false))
                .clicked();
        });
    });
    ui.separator();
    close
}

fn tabs(ui: &mut egui::Ui, labels: &[&str], current: &mut usize) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (i, label) in labels.iter().enumerate() {
            let selected = *current == i;
            let font = if selected {
                bold(12.0)
            } else {
                theme::semibold(12.0)
            };
            let width = ui
                .painter()
                .layout_no_wrap((*label).to_owned(), font.clone(), Color32::WHITE)
                .size()
                .x
                + 32.0;
            let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
            let fill = if selected {
                hex(0x283037)
            } else if response.hovered() {
                hex(0x232930)
            } else {
                hex(0x1e2328)
            };
            ui.painter().rect(
                rect,
                egui::CornerRadius {
                    nw: 6,
                    ne: 6,
                    sw: 0,
                    se: 0,
                },
                fill,
                Stroke::new(1.0, theme::BORDER),
                egui::StrokeKind::Inside,
            );
            if selected {
                ui.painter().line_segment(
                    [
                        rect.left_bottom() + vec2(1.0, -1.0),
                        rect.right_bottom() + vec2(-1.0, -1.0),
                    ],
                    Stroke::new(2.0, NEON),
                );
            }
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                *label,
                font,
                if selected { NEON } else { theme::MUTED },
            );
            if response.clicked() {
                *current = i;
            }
        }
    });
}

fn key_table(ui: &mut egui::Ui, headers: [&str; 2], rows: &[(&str, &str)]) {
    egui::Grid::new(headers[0])
        .striped(true)
        .num_columns(2)
        .spacing(vec2(16.0, 6.0))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(headers[0])
                    .font(bold(11.0))
                    .color(theme::CYAN),
            );
            ui.label(
                egui::RichText::new(headers[1])
                    .font(bold(11.0))
                    .color(theme::CYAN),
            );
            ui.end_row();
            for (key, action) in rows {
                ui.label(egui::RichText::new(*key).font(bold(pt(10.0))).color(NEON));
                ui.label(egui::RichText::new(*action).color(hex(0xc8d6e0)));
                ui.end_row();
            }
        });
}

const SHORTCUTS: &[(&str, &str)] = &[
    (
        "Ctrl + O",
        "Display the Open File dialog box or drag & drop.",
    ),
    ("ESC", "Close currently open board or deselect."),
    ("SPACE", "Flip the board (Toggle Top / Bottom side)."),
    ("H", "Flip the board Horizontally (Mirror X)."),
    ("V", "Flip the board Vertically (Mirror Y)."),
    ("F", "Zoom the board to fit window."),
    ("+ / -", "Zoom the board In / Out."),
    ("R", "Rotate the board clockwise 90°."),
    (", / .", "Rotate the board anticlockwise / clockwise."),
    ("TAB", "Switch between Part and Net tabs."),
    ("Arrow Keys", "Move the board Left / Up / Right / Down."),
    ("A / W / D / S", "Move the center crosshair mark '+'."),
];

const MOUSE: &[(&str, &str)] = &[
    (
        "LEFT [click]",
        "Select a part, pin or pad under the cursor.",
    ),
    (
        "LEFT [hold down and move]",
        "Moves / pans the board in any direction.",
    ),
    ("MIDDLE [drag]", "Pan board across screen."),
    (
        "WHEEL [scroll]",
        "Smooth zoom In / Out centered at the cursor.",
    ),
    ("RIGHT [click]", "Context menu (Flip, Rotate, Zoom to fit)."),
    ("PDF: WHEEL [scroll]", "Scroll through the schematic pages."),
    (
        "PDF: LEFT or RIGHT [hold] + WHEEL",
        "Zoom the schematic In / Out at the cursor (no keyboard needed).",
    ),
    (
        "PDF: CTRL + WHEEL",
        "Zoom the schematic In / Out at the cursor.",
    ),
];

/// Options → Mouse: three speed sliders and smooth scrolling.
fn mouse_tab(ui: &mut egui::Ui, mouse: &mut MouseSettings) {
    let percent = |v: f64, _: std::ops::RangeInclusive<usize>| format!("{:.0}%", v * 100.0);
    let row = |ui: &mut egui::Ui,
               title: &str,
               hint: &str,
               value: &mut f32,
               range: std::ops::RangeInclusive<f32>| {
        ui.label(
            egui::RichText::new(title)
                .font(bold(12.0))
                .color(theme::CYAN),
        );
        ui.horizontal(|ui| {
            ui.spacing_mut().slider_width = 300.0;
            ui.add(
                egui::Slider::new(value, range)
                    .step_by(0.05)
                    .custom_formatter(percent)
                    .custom_parser(|text| {
                        text.trim()
                            .trim_end_matches('%')
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .map(|v| v / 100.0)
                    }),
            );
        });
        ui.label(
            egui::RichText::new(hint)
                .font(regular(10.5))
                .color(hex(0x8899a6)),
        );
        ui.add_space(6.0);
    };
    row(
        ui,
        "Mouse Scroll Speed",
        "How far the schematic PDF moves for each wheel notch.",
        &mut mouse.scroll_speed,
        MouseSettings::SCROLL_RANGE,
    );
    row(
        ui,
        "Mouse Move (Drag) Speed",
        "How fast the board and the PDF follow the mouse when dragged.",
        &mut mouse.drag_speed,
        MouseSettings::DRAG_RANGE,
    );
    row(
        ui,
        "Mouse Wheel Zoom Speed",
        "How much one wheel notch zooms the board (Ctrl+Wheel in the PDF).",
        &mut mouse.zoom_speed,
        MouseSettings::ZOOM_RANGE,
    );
    ui.checkbox(&mut mouse.smooth_scroll, "Smooth scrolling in the PDF");
    ui.add_space(4.0);
    if theme::text_button(ui, "Reset to Default", vec2(130.0, 26.0), false, true).clicked() {
        *mouse = MouseSettings::default();
    }
}

/// Shows the open dialog; returns false when it should close.
pub fn show(
    ctx: &egui::Context,
    dialog: Dialog,
    options: &mut OptionsState,
    controls_tab: &mut usize,
    logo: Option<&TextureHandle>,
) -> bool {
    let mut keep = true;
    let modal = egui::Modal::new(Id::new(("dialog", dialog as u8))).frame(frame()).show(ctx, |ui| match dialog {
        Dialog::Options => {
            ui.set_width(456.0);
            if title_bar(ui, "Options") {
                keep = false;
            }
            tabs(ui, &["General", "Graphics", "Associations", "Mouse"], &mut options.tab);
            egui::Frame::NONE.stroke(Stroke::new(1.0, theme::BORDER)).corner_radius(6).inner_margin(10).show(ui, |ui| {
                ui.set_min_size(vec2(432.0, 200.0));
                match options.tab {
                    0 => {
                        ui.checkbox(&mut options.single_instance, "Use Only One Instance of Program (Open New Files in Same Window)");
                        ui.checkbox(&mut options.fullscreen, "Launch BoardViewer in Full Screen");
                        ui.checkbox(&mut options.remember_position, "Remember Window Position and Size");
                    }
                    1 => {
                        ui.label(egui::RichText::new("Graphics Rendering").font(bold(12.0)).color(theme::CYAN));
                        ui.label("Graphics Engine:");
                        let engines = ["Hardware Accelerated (Vector Engine)", "Standard GDI / Software"];
                        egui::ComboBox::from_id_salt("engine").width(300.0).selected_text(engines[options.engine]).show_index(ui, &mut options.engine, 2, |i| engines[i]);
                        ui.label("Antialiasing Quality:");
                        let quality = ["High Quality (Smooth)", "Fast (Low Quality)"];
                        egui::ComboBox::from_id_salt("aa").width(300.0).selected_text(quality[options.antialias]).show_index(ui, &mut options.antialias, 2, |i| quality[i]);
                    }
                    3 => mouse_tab(ui, &mut options.mouse),
                    _ => {
                        ui.label(egui::RichText::new("Supported BoardView file extensions:").strong().color(theme::CYAN));
                        for (i, ext) in [".tvw (TeboView)", ".fz (Fabmaster)", ".brd (Cadence / Eagle)", ".cad (GenCAD)", ".bdv (BoardView)"].iter().enumerate() {
                            ui.checkbox(&mut options.associations[i], *ext);
                        }
                    }
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::text_button(ui, "Cancel", vec2(90.0, 30.0), false, true).clicked() {
                        keep = false;
                    }
                    if theme::text_button(ui, "Save", vec2(90.0, 30.0), true, true).clicked() {
                        options.saved = true;
                        keep = false;
                    }
                });
            });
        }
        Dialog::Controls => {
            ui.set_width(536.0);
            if title_bar(ui, "Controls - Keyboard and Mouse") {
                keep = false;
            }
            tabs(ui, &["Keyboard", "Mouse"], controls_tab);
            egui::Frame::NONE.fill(theme::TABLE_BG).stroke(Stroke::new(1.0, theme::BORDER)).corner_radius(6).inner_margin(10).show(ui, |ui| {
                ui.set_min_size(vec2(512.0, 300.0));
                if *controls_tab == 0 {
                    key_table(ui, ["Key", "Action"], SHORTCUTS);
                } else {
                    key_table(ui, ["Mouse Action", "Function"], MOUSE);
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::text_button(ui, "Close", vec2(100.0, 30.0), true, true).clicked() {
                        keep = false;
                    }
                });
            });
        }
        Dialog::About => {
            ui.set_width(366.0);
            if title_bar(ui, "About BoardViewer") {
                keep = false;
            }
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                if let Some(logo) = logo {
                    ui.image((logo.id(), vec2(54.0, 54.0)));
                }
                ui.label(egui::RichText::new("BoardViewer").font(bold(18.0)).color(hex(0x4cd3e3)));
                ui.label(
                    egui::RichText::new("Version 1.0.0 (x64 Native)\nHigh Performance Laptop Motherboard Repair Viewer\nPowered by R1 IT LAB & Cyberpunk Suite")
                        .font(regular(12.0))
                        .color(hex(0x94a3b8)),
                );
                if theme::text_button(ui, "OK", vec2(100.0, 30.0), true, true).clicked() {
                    keep = false;
                }
            });
        }
    });
    keep && !modal.should_close()
}

/// `QMessageBox.critical(self, "Error Opening File", …)`.
pub fn error(ctx: &egui::Context, message: &str) -> bool {
    let mut keep = true;
    let modal = egui::Modal::new(Id::new("error-dialog"))
        .frame(frame())
        .show(ctx, |ui| {
            ui.set_max_width(460.0);
            if title_bar(ui, "Error Opening File") {
                keep = false;
            }
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                ui.painter()
                    .circle_filled(rect.center(), 15.0, hex(0xe53935));
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    "✕",
                    bold(16.0),
                    Color32::WHITE,
                );
                ui.add(
                    egui::Label::new(egui::RichText::new(message).color(theme::TEXT_BRIGHT)).wrap(),
                );
            });
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::text_button(ui, "OK", vec2(90.0, 30.0), true, true).clicked() {
                    keep = false;
                }
            });
        });
    keep && !modal.should_close()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_settings_load_safely() {
        // Missing fields take their defaults; out-of-range values are clamped.
        let partial: MouseSettings = serde_json::from_str(r#"{"scroll_speed": 2.5}"#).unwrap();
        assert_eq!(partial.scroll_speed, 2.5);
        assert_eq!(partial.drag_speed, 1.0);
        assert!(partial.smooth_scroll);
        let wild = MouseSettings {
            scroll_speed: 99.0,
            drag_speed: -3.0,
            zoom_speed: f32::NAN,
            smooth_scroll: false,
        }
        .clamped();
        assert_eq!(wild.scroll_speed, *MouseSettings::SCROLL_RANGE.end());
        assert_eq!(wild.drag_speed, *MouseSettings::DRAG_RANGE.start());
        assert_eq!(wild.zoom_speed, 1.0);
        assert!(!wild.smooth_scroll);
    }
}
