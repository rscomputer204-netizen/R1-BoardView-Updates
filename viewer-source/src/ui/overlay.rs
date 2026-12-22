//! Port of `app/ui/loading_overlay.py` (animated spinner over the window).
use super::theme::{pt, regular, semibold};
use eframe::egui::{self, Align2, Color32, Id, Pos2, Sense, Shape, Stroke, pos2};
use std::time::Instant;

fn arc(center: Pos2, radius: f32, start_deg: f32, span_deg: f32) -> Vec<Pos2> {
    (0..=32)
        .map(|i| {
            let a = (start_deg + span_deg * i as f32 / 32.0).to_radians();
            pos2(center.x + radius * a.cos(), center.y - radius * a.sin())
        })
        .collect()
}

pub fn show(ctx: &egui::Context, filename: &str, started: Instant) {
    let screen = ctx.content_rect();
    egui::Area::new(Id::new("loading-overlay"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
            let p = ui.painter();
            p.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(10, 14, 18, 210));
            let ticks = (started.elapsed().as_secs_f32() * 60.0) as u32;
            let angle = (ticks as f32 * 4.0) % 360.0;
            let dot_phase = ticks % 45;
            let c = rect.center();
            let ring = 52.0;
            p.circle_stroke(c, ring, Stroke::new(4.0, Color32::from_rgb(22, 60, 72)));
            let cyan = Color32::from_rgb(14, 246, 253);
            p.add(Shape::line(
                arc(c, ring, -angle, 100.0),
                Stroke::new(4.0, cyan),
            ));
            p.add(Shape::line(
                arc(c, 38.0, angle * 1.6 + 180.0, 60.0),
                Stroke::new(2.5, Color32::from_rgba_unmultiplied(76, 211, 227, 160)),
            ));
            p.circle_filled(c, 3.5, cyan);
            for i in 0..3u32 {
                let phase = (dot_phase + 45 - i * 15) % 45;
                let alpha = if phase < 15 {
                    255
                } else {
                    255u32.saturating_sub((phase - 15) * 12).max(60)
                };
                p.circle_filled(
                    pos2(c.x + (i as f32 - 1.0) * 14.0, c.y + ring + 22.0),
                    3.5,
                    Color32::from_rgba_unmultiplied(14, 246, 253, alpha as u8),
                );
            }
            p.text(
                pos2(c.x, c.y + ring + 48.0),
                Align2::CENTER_CENTER,
                "Opening file(s)...",
                semibold(pt(11.0)),
                Color32::from_rgb(230, 240, 245),
            );
            if !filename.is_empty() {
                let chars: Vec<char> = filename.chars().collect();
                let shown = if chars.len() <= 60 {
                    filename.to_owned()
                } else {
                    format!(
                        "...{}",
                        chars[chars.len() - 57..].iter().collect::<String>()
                    )
                };
                p.text(
                    pos2(c.x, c.y + ring + 72.0),
                    Align2::CENTER_CENTER,
                    shown,
                    regular(pt(9.0)),
                    Color32::from_rgb(100, 140, 150),
                );
            }
        });
    ctx.request_repaint();
}
