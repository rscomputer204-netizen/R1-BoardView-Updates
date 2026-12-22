//! Port of `app/parsers/cad_parser.py` (Samsung CAD and GenCAD).
use super::pytext::{file_text, float, readlines, split, strip};
use crate::models::{Board, Layer, OutlineSegment, Part, Pin, TestPoint};
use indexmap::IndexMap;
use std::collections::HashMap;

pub fn parse(path: &std::path::Path, name: String) -> Result<Board, String> {
    let text = file_text(path)?;
    let lines = readlines(&text);
    let mut board = Board::new(path.to_string_lossy(), name);
    if lines.iter().take(50).any(|l| strip(l).starts_with('$')) {
        parse_gencad(&lines, &mut board);
    } else {
        parse_samsung(&lines, &mut board);
    }
    board.finalize();
    Ok(board)
}

fn parse_samsung(lines: &[&str], board: &mut Board) {
    let mut net = String::new();
    let mut layers: HashMap<String, Layer> = HashMap::new();
    for line in lines {
        let line = strip(line);
        if line.is_empty() {
            continue;
        }
        let t = split(line);
        match t[0].to_uppercase().as_str() {
            "COMP" if t.len() >= 8 => {
                let layer = if t[7] == "2" {
                    Layer::Bottom
                } else {
                    Layer::Top
                };
                layers.insert(t[2].to_owned(), layer);
                if !board.parts.contains_key(t[2]) {
                    board.set_part(Part::new(t[2], layer));
                }
            }
            "NET" if t.len() >= 2 => net = t[1].to_owned(),
            "C_PIN" if t.len() >= 5 => {
                if let (Some(x), Some(y)) = (float(t[3]), float(t[4])) {
                    let layer = layers.get(t[1]).copied().unwrap_or(Layer::Top);
                    let pin_one = t[2] == "1" || t[2] == "A1";
                    board.add_pin(Pin::circle(t[1], t[2], &net, x, y, layer, 18.0, pin_one));
                }
            }
            "N_VIA" if t.len() >= 3 => {
                if let (Some(x), Some(y)) = (float(t[1]), float(t[2])) {
                    board.test_points.push(TestPoint {
                        name: "VIA".into(),
                        net_name: net.clone(),
                        x,
                        y,
                        layer: Layer::Top,
                        radius: 12.0,
                    });
                }
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct Component {
    cx: f64,
    cy: f64,
    layer: Layer,
    rotation: f64,
    shape: String,
}

fn parse_gencad(lines: &[&str], board: &mut Board) {
    let mut shapes: HashMap<String, Vec<(String, f64, f64)>> = HashMap::new();
    let mut components: IndexMap<String, Component> = IndexMap::new();
    let mut signals: IndexMap<String, Vec<(String, String)>> = IndexMap::new();
    let mut section = String::new();
    let mut shape: Option<String> = None;
    let mut component: Option<String> = None;
    let mut signal = String::new();
    for line in lines {
        let line = strip(line);
        if line.is_empty() {
            continue;
        }
        if line.starts_with('$') {
            section = split(line)[0].to_uppercase();
            continue;
        }
        let t = split(line);
        let command = t[0].to_uppercase();
        match section.as_str() {
            "$SHAPES" => {
                if command == "SHAPE" && t.len() > 1 {
                    shapes.insert(t[1].to_owned(), Vec::new());
                    shape = Some(t[1].to_owned());
                } else if command == "PIN"
                    && t.len() >= 5
                    && let Some(current) = &shape
                    && let (Some(x), Some(y)) = (float(t[3]), float(t[4]))
                {
                    shapes
                        .entry(current.clone())
                        .or_default()
                        .push((t[1].to_owned(), x, y));
                }
            }
            "$COMPONENTS" => {
                if command == "COMPONENT" && t.len() > 1 {
                    components.insert(t[1].to_owned(), Component::default());
                    component = Some(t[1].to_owned());
                } else if let Some(entry) = component.as_ref().and_then(|c| components.get_mut(c)) {
                    match command.as_str() {
                        "PLACE" if t.len() >= 3 => {
                            // Python assigns cx before converting cy.
                            if let Some(x) = float(t[1]) {
                                entry.cx = x;
                                if let Some(y) = float(t[2]) {
                                    entry.cy = y;
                                }
                            }
                        }
                        "LAYER" if t.len() > 1 => {
                            entry.layer = if t[1].to_uppercase().contains("BOT") {
                                Layer::Bottom
                            } else {
                                Layer::Top
                            };
                        }
                        "ROTATION" if t.len() > 1 => {
                            if let Some(r) = float(t[1]) {
                                entry.rotation = r;
                            }
                        }
                        "SHAPE" if t.len() > 1 => entry.shape = t[1].to_owned(),
                        _ => {}
                    }
                }
            }
            "$SIGNALS" => {
                if command == "SIGNAL" {
                    signal = t.get(1).copied().unwrap_or("").to_owned();
                } else if command == "NODE" && !signal.is_empty() && t.len() >= 3 {
                    signals
                        .entry(signal.clone())
                        .or_default()
                        .push((t[1].to_owned(), t[2].to_owned()));
                }
            }
            "$BOARD" => {
                if command == "LINE"
                    && t.len() >= 5
                    && let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                        (float(t[1]), float(t[2]), float(t[3]), float(t[4]))
                {
                    board.outlines.push(OutlineSegment { x1, y1, x2, y2 });
                }
            }
            _ => {}
        }
    }
    let mut pin_signal: HashMap<(&str, &str), &str> = HashMap::new();
    for (name, nodes) in &signals {
        for (c, p) in nodes {
            pin_signal.insert((c.as_str(), p.as_str()), name.as_str());
        }
    }
    for (name, info) in &components {
        let mut part = Part::new(name.clone(), info.layer);
        (part.x, part.y, part.rotation) = (info.cx, info.cy, info.rotation);
        board.set_part(part);
        let radians = info.rotation.to_radians();
        let (sin, cos) = radians.sin_cos();
        let bottom = info.layer == Layer::Bottom;
        for (number, rx, ry) in shapes.get(&info.shape).map_or(&[][..], Vec::as_slice) {
            let rx = if bottom { -rx } else { *rx };
            let x = info.cx + rx * cos - ry * sin;
            let y = info.cy + rx * sin + ry * cos;
            let net = pin_signal
                .get(&(name.as_str(), number.as_str()))
                .copied()
                .unwrap_or("");
            let pin_one = number == "1" || number == "A1";
            board.add_pin(Pin::circle(
                name, number, net, x, y, info.layer, 18.0, pin_one,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gencad_places_rotated_mirrored_pins() {
        let text = "$SHAPES\nSHAPE S2\nPIN 1 P 10 0\nPIN 2 P -10 0\n$COMPONENTS\nCOMPONENT U1\nPLACE 100 200\nLAYER BOTTOM\nROTATION 90\nSHAPE S2\n$SIGNALS\nSIGNAL GND\nNODE U1 1\n$BOARD\nLINE 0 0 10 0\n";
        let lines = readlines(text);
        let mut board = Board::default();
        parse_gencad(&lines, &mut board);
        let pin = &board.pins[0];
        assert!((pin.x - 100.0).abs() < 1e-9 && (pin.y - 190.0).abs() < 1e-9);
        assert_eq!(pin.net_name, "GND");
        assert_eq!(pin.layer, Layer::Bottom);
        assert_eq!(board.outlines.len(), 1);
    }
}
