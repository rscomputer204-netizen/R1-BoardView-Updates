//! Vector toolbar icons, drawn like `app/ui/icons.py` on a 24 x 24 grid.
use super::theme::hex;
use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, pos2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    RotateCcw,
    RotateCw,
    ZoomOut,
    ZoomFit,
    ZoomIn,
    Search,
}

const NEON: Color32 = hex(0x0ef6fd);
const TEAL: Color32 = hex(0x2ac4db);

fn arc(center: Pos2, radius: f32, start_deg: f32, span_deg: f32) -> Vec<Pos2> {
    (0..=40)
        .map(|i| {
            let angle = (start_deg + span_deg * i as f32 / 40.0).to_radians();
            pos2(
                center.x + radius * angle.cos(),
                center.y - radius * angle.sin(),
            )
        })
        .collect()
}

/// Paint `icon` into a square `rect`; `dim` renders the greyscale disabled icon like Qt.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, dim: bool) {
    let scale = rect.width() / 24.0;
    let at = |x: f32, y: f32| rect.min + Vec2::new(x, y) * scale;
    let c = |color: Color32| {
        if !dim {
            return color;
        }
        let luma =
            (u16::from(color.r()) * 3 + u16::from(color.g()) * 6 + u16::from(color.b())) / 10;
        let level = (f32::from(luma as u8) * 0.5) as u8 + 45;
        Color32::from_rgba_premultiplied(level, level, level, color.a())
    };
    let stroke = |width: f32, color: Color32| Stroke::new(width * scale, c(color));
    let painter = &painter.with_clip_rect(rect.expand(2.0));
    let lens = || {
        painter.circle(
            at(9.5, 9.5),
            6.5 * scale,
            c(Color32::from_rgba_unmultiplied(27, 75, 94, 100)),
            stroke(2.2, TEAL),
        );
        painter.line_segment([at(13.0, 13.0), at(20.0, 20.0)], stroke(2.5, hex(0xc8d6e0)));
    };
    match icon {
        Icon::RotateCcw | Icon::RotateCw => {
            let ccw = icon == Icon::RotateCcw;
            let (start, span) = if ccw { (45.0, 250.0) } else { (-45.0, -250.0) };
            painter.add(Shape::line(
                arc(at(12.0, 13.0), 8.0 * scale, start, span),
                stroke(2.2, TEAL),
            ));
            let head = if ccw {
                [at(3.0, 11.0), at(8.0, 4.0), at(11.0, 10.0)]
            } else {
                [at(21.0, 11.0), at(16.0, 4.0), at(13.0, 10.0)]
            };
            painter.add(Shape::convex_polygon(head.to_vec(), c(NEON), Stroke::NONE));
        }
        Icon::ZoomIn => {
            lens();
            painter.line_segment([at(6.0, 9.0), at(13.0, 9.0)], stroke(2.2, NEON));
            painter.line_segment([at(9.5, 5.5), at(9.5, 12.5)], stroke(2.2, NEON));
        }
        Icon::ZoomOut => {
            lens();
            painter.line_segment([at(6.0, 9.0), at(13.0, 9.0)], stroke(2.2, hex(0xf43f5e)));
        }
        Icon::ZoomFit => {
            lens();
            painter.rect_stroke(
                Rect::from_min_max(at(6.0, 6.0), at(13.0, 13.0)),
                0.0,
                stroke(2.0, hex(0x38bdf8)),
                StrokeKind::Middle,
            );
        }
        Icon::Search => {
            painter.circle_stroke(at(9.0, 9.0), 5.0 * scale, stroke(2.0, hex(0x4cd3e3)));
            painter.line_segment([at(12.0, 12.0), at(19.0, 19.0)], stroke(2.0, hex(0x4cd3e3)));
        }
    }
}
