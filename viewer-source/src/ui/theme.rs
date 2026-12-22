//! Colours, fonts and painting helpers that reproduce the Python edition's
//! Qt stylesheet (`app/ui/styles.py`, "Cyberpunk Charcoal & Neon Teal").
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Painter,
    Pos2, Rect, Stroke, StrokeKind, Vec2, epaint::Mesh, pos2,
};
use std::sync::Arc;

pub const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const WINDOW: Color32 = hex(0x171a1d);
pub const TEXT: Color32 = hex(0xc8d6e0);
pub const TEXT_BRIGHT: Color32 = hex(0xe2e8f0);
pub const MUTED: Color32 = hex(0x94a3b8);
pub const NEON: Color32 = hex(0x0ef6fd);
pub const CYAN: Color32 = hex(0x4cd3e3);
pub const TEAL: Color32 = hex(0x2ac4db);
pub const BORDER: Color32 = hex(0x283039);
pub const BUTTON_BORDER: Color32 = hex(0x333d47);
pub const INPUT_BG: Color32 = hex(0x14171a);
pub const INPUT_BORDER: Color32 = hex(0x283038);
pub const TABLE_BG: Color32 = hex(0x121518);
pub const TABLE_ALT: Color32 = hex(0x171b1f);
pub const TABLE_GRID: Color32 = hex(0x1c2228);
pub const HEADER_BG: Color32 = hex(0x1a1e22);
pub const SELECTION: Color32 = hex(0x1b4b5e);
pub const DIALOG: Color32 = hex(0x1c2024);
pub const DISABLED_TEXT: Color32 = hex(0x454f59);

/// Qt point sizes at 96 DPI, in egui points (pixels).
pub fn pt(points: f32) -> f32 {
    points * 4.0 / 3.0
}

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

/// Segoe UI (the Qt edition's font) with egui's fonts as fallbacks for symbols.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let dir = std::env::var_os("WINDIR")
        .map_or_else(|| std::path::PathBuf::from(r"C:\Windows"), Into::into)
        .join("Fonts");
    for (key, file, family) in [
        ("segoe", "segoeui.ttf", FontFamily::Proportional),
        (
            "segoe-semibold",
            "seguisb.ttf",
            FontFamily::Name("semibold".into()),
        ),
        (
            "segoe-bold",
            "segoeuib.ttf",
            FontFamily::Name("bold".into()),
        ),
    ] {
        let mut stack = fallback.clone();
        // Segoe UI Symbol supplies ✕ ◀ ▶ like Qt's font fallback on Windows.
        if let Ok(bytes) = std::fs::read(dir.join("seguisym.ttf")) {
            fonts
                .font_data
                .entry("segoe-symbol".into())
                .or_insert_with(|| Arc::new(FontData::from_owned(bytes)));
            stack.insert(0, "segoe-symbol".into());
        }
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            fonts
                .font_data
                .insert(key.into(), Arc::new(FontData::from_owned(bytes)));
            stack.insert(0, key.into());
        }
        fonts.families.insert(family, stack);
    }
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    ctx.set_theme(egui::Theme::Dark);
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    let mut v = egui::Visuals::dark();
    v.panel_fill = WINDOW;
    v.window_fill = DIALOG;
    v.window_stroke = Stroke::new(1.0, TEAL);
    v.window_corner_radius = CornerRadius::same(6);
    v.menu_corner_radius = CornerRadius::same(6);
    v.extreme_bg_color = INPUT_BG;
    v.faint_bg_color = TABLE_ALT;
    v.override_text_color = None;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.noninteractive.bg_fill = WINDOW;
    for (state, fill, stroke, fg) in [
        (&mut v.widgets.inactive, hex(0x20252a), INPUT_BORDER, TEXT),
        (&mut v.widgets.hovered, hex(0x232930), TEAL, NEON),
        (&mut v.widgets.active, hex(0x191c20), NEON, NEON),
        (&mut v.widgets.open, hex(0x232930), TEAL, NEON),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, stroke);
        state.fg_stroke = Stroke::new(1.0, fg);
        state.corner_radius = CornerRadius::same(4);
        state.expansion = 0.0;
    }
    v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    v.widgets.hovered.weak_bg_fill = SELECTION;
    v.selection.bg_fill = SELECTION;
    v.selection.stroke = Stroke::new(1.0, NEON);
    v.hyperlink_color = NEON;
    ctx.set_visuals(v);
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(6.0, 4.0);
        style.spacing.button_padding = egui::vec2(10.0, 4.0);
        style.spacing.menu_margin = egui::Margin::same(5);
        style.spacing.interact_size.y = 24.0;
        style.spacing.scroll = egui::style::ScrollStyle {
            bar_width: 8.0,
            floating: false,
            ..egui::style::ScrollStyle::solid()
        };
        style.spacing.scroll.fade.strength = 0.0;
        style
            .text_styles
            .insert(egui::TextStyle::Body, regular(12.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, regular(12.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, regular(11.0));
        style
            .text_styles
            .insert(egui::TextStyle::Monospace, FontId::monospace(12.0));
        style.interaction.tooltip_delay = 0.35;
    });
}

/// Rounded rectangle filled with a linear gradient (`stops` are 0..1 positions).
pub fn gradient_rect(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    stops: &[(f32, Color32)],
    horizontal: bool,
) {
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let mut outline = Vec::with_capacity(32);
    for (corner, start) in [
        (pos2(rect.max.x - r, rect.min.y + r), -90.0_f32),
        (pos2(rect.max.x - r, rect.max.y - r), 0.0),
        (pos2(rect.min.x + r, rect.max.y - r), 90.0),
        (pos2(rect.min.x + r, rect.min.y + r), 180.0),
    ] {
        for step in 0..=6 {
            let angle = (start + step as f32 * 15.0).to_radians();
            outline.push(corner + Vec2::angled(angle) * r);
        }
    }
    let color_at = |p: Pos2| {
        let t = if horizontal {
            (p.x - rect.min.x) / rect.width()
        } else {
            (p.y - rect.min.y) / rect.height()
        };
        let t = t.clamp(0.0, 1.0);
        let mut previous = stops[0];
        for &stop in stops {
            if t <= stop.0 {
                let span = (stop.0 - previous.0).max(1e-6);
                return previous.1.lerp_to_gamma(stop.1, (t - previous.0) / span);
            }
            previous = stop;
        }
        previous.1
    };
    let mut mesh = Mesh::default();
    let center = rect.center();
    mesh.colored_vertex(center, color_at(center));
    for &p in &outline {
        mesh.colored_vertex(p, color_at(p));
    }
    let n = outline.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    painter.add(mesh);
}

pub const ACTIVE_GRADIENT: [(f32, Color32); 3] = [
    (0.0, hex(0x8fe3ea)),
    (0.4, hex(0x3598a6)),
    (1.0, hex(0x247d8a)),
];

/// Visual state shared by the Qt QToolButton / QPushButton styles.
pub struct ButtonLook {
    pub hovered: bool,
    pub pressed: bool,
    pub enabled: bool,
    pub active: bool,
}

/// Paints a Qt-style push button frame and returns its text colour.
pub fn paint_button(painter: &Painter, rect: Rect, look: &ButtonLook, radius: f32) -> Color32 {
    // Qt keeps the [active="true"] gradient even on disabled buttons.
    if look.active {
        gradient_rect(painter, rect, radius, &ACTIVE_GRADIENT, true);
        painter.rect_stroke(rect, radius, Stroke::new(1.0, NEON), StrokeKind::Inside);
        return hex(0x0d171c);
    }
    let (top, bottom, border, text) = if !look.enabled {
        (hex(0x181b1e), hex(0x181b1e), hex(0x24292e), DISABLED_TEXT)
    } else if look.pressed {
        (hex(0x191c20), hex(0x191c20), NEON, NEON)
    } else if look.hovered {
        (hex(0x2f373f), hex(0x242a30), TEAL, CYAN)
    } else {
        (hex(0x252a2e), hex(0x1c2024), BUTTON_BORDER, TEXT)
    };
    gradient_rect(painter, rect, radius, &[(0.0, top), (1.0, bottom)], false);
    painter.rect_stroke(rect, radius, Stroke::new(1.0, border), StrokeKind::Inside);
    text
}

/// A Qt-style push button with centred text.
pub fn text_button(
    ui: &mut egui::Ui,
    label: &str,
    size: Vec2,
    active: bool,
    enabled: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        size,
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let look = ButtonLook {
        hovered: enabled && response.hovered(),
        pressed: enabled && response.is_pointer_button_down_on(),
        enabled,
        active,
    };
    let color = paint_button(ui.painter(), rect, &look, 6.0);
    let font = if active { bold(12.0) } else { semibold(12.0) };
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, label, font, color);
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// The small "accent outline" button used for "Open File..." and "Open PDF...".
pub fn outline_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let font = bold(11.0);
    let width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE)
        .size()
        .x
        + 26.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 27.0), egui::Sense::click());
    let hovered = response.hovered();
    ui.painter().rect(
        rect,
        4.0,
        if hovered { NEON } else { hex(0x1b232a) },
        Stroke::new(1.0, TEAL),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        if hovered { Color32::BLACK } else { CYAN },
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}
