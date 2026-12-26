//! Port of `app/parsers/brd_parser.py` (TopTest/TestVue and Quanta/Allegro BRD).
use super::pytext::{float, int, latin1, split, splitlines, strip};
use crate::models::{Board, Layer, Part, Pin, TestPoint};
use std::collections::HashMap;

pub const ENCODED_HEADER: [u8; 4] = [0x23, 0xE2, 0x63, 0x28];

pub fn decode_brd_data(raw: &[u8]) -> String {
    if raw.len() >= 4 && raw[..4] == ENCODED_HEADER {
        let decoded: Vec<u8> = raw
            .iter()
            .map(|&b| {
                if matches!(b, 10 | 13 | 0) {
                    b
                } else {
                    !(((b >> 6) & 3) | (b << 2))
                }
            })
            .collect();
        return latin1(&decoded);
    }
    match std::str::from_utf8(raw) {
        Ok(text) => text.to_owned(),
        Err(_) => latin1(raw),
    }
}

/// Python list indexing, including negative indices.
fn py_index<T>(items: &[T], index: i128) -> Result<&T, String> {
    let real = if index < 0 {
        index + items.len() as i128
    } else {
        index
    };
    usize::try_from(real)
        .ok()
        .and_then(|i| items.get(i))
        .ok_or_else(|| "list index out of range".to_owned())
}

pub fn parse(path: &std::path::Path, name: String) -> Result<Board, String> {
    let raw = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = decode_brd_data(&raw);
    let lines = splitlines(&text);
    let mut board = Board::new(path.to_string_lossy(), name);
    let quanta = lines.iter().take(25).any(|l| {
        l.contains("BRDOUT:") || (l.starts_with("NETS:") && !l.starts_with("str_length:"))
    });
    if quanta {
        parse_quanta(&lines, &mut board)?;
    } else {
        parse_toptest(&lines, &mut board);
    }
    board.finalize();
    Ok(board)
}

fn layer_of(value: i128) -> Layer {
    if value == 2 {
        Layer::Bottom
    } else {
        Layer::Top
    }
}

struct QuantaPart {
    part: Part,
    pin_offset: i128,
}

type RawPin = (f64, f64, i128, i128);

/// Some BRDOUT writers emit side-0 pads in the opposite Y frame from the
/// owning component. Require unanimous box evidence among those pads;
/// never guess from the connector's name, size or apparent aspect ratio.
fn reflected_neutral_pads(part: &Part, pins: &[RawPin], axis_sum: f64) -> bool {
    const EPS: f64 = 2.0; // Quantized integer coordinates can differ by a unit.
    if !part.has_bbox() || !axis_sum.is_finite() {
        return false;
    }
    let inside = |x: f64, y: f64| {
        x >= part.min_x - EPS
            && x <= part.max_x + EPS
            && y >= part.min_y - EPS
            && y <= part.max_y + EPS
    };
    let mut evidence = false;
    for &(x, y, _, side) in pins {
        if side == 0 {
            if !inside(x, axis_sum - y) {
                return false;
            }
            evidence |= !inside(x, y);
        } else if !inside(x, y) {
            return false; // Not a reliable owner box / not just a neutral-pad issue.
        }
    }
    evidence
}

fn parse_quanta(lines: &[&str], board: &mut Board) -> Result<(), String> {
    let mut section = "";
    let mut outline = Vec::new();
    let mut nets: HashMap<i128, String> = HashMap::new();
    let mut parts: Vec<QuantaPart> = Vec::new();
    let mut pins: Vec<RawPin> = Vec::new();
    let mut nails: Vec<(String, f64, f64, i128, Layer)> = Vec::new();
    for line in lines {
        let line = strip(line);
        if line.is_empty() {
            continue;
        }
        let marker = ["BRDOUT:", "NETS:", "PARTS:", "PINS:", "NAILS:"]
            .into_iter()
            .find(|m| line.starts_with(m));
        if let Some(marker) = marker {
            section = marker;
            continue;
        }
        let t = split(line);
        match section {
            "BRDOUT:" if t.len() >= 2 => {
                if let (Some(x), Some(y)) = (float(t[0]), float(t[1])) {
                    outline.push((x, y));
                }
            }
            "NETS:" if t.len() >= 2 => {
                if let Some(id) = int(t[0]) {
                    nets.insert(id, t[1].to_owned());
                }
            }
            "PARTS:" if t.len() >= 7 => {
                if let (Some(x1), Some(y1), Some(x2), Some(y2), Some(offset), Some(layer)) = (
                    float(t[1]),
                    float(t[2]),
                    float(t[3]),
                    float(t[4]),
                    int(t[5]),
                    int(t[6]),
                ) {
                    let mut part = Part::new(t[0], layer_of(layer));
                    (part.min_x, part.min_y, part.max_x, part.max_y) =
                        (x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2));
                    part.source_box = Some([part.min_x, part.min_y, part.max_x, part.max_y]);
                    parts.push(QuantaPart {
                        part,
                        pin_offset: offset,
                    });
                }
            }
            "PINS:" if t.len() >= 4 => {
                if let (Some(x), Some(y), Some(net), Some(layer)) =
                    (float(t[0]), float(t[1]), int(t[2]), int(t[3]))
                {
                    pins.push((x, y, net, layer));
                }
            }
            "NAILS:" if t.len() >= 5 => {
                if let (Some(x), Some(y), Some(net), Some(layer)) =
                    (float(t[1]), float(t[2]), int(t[3]), int(t[4]))
                {
                    nails.push((t[0].to_owned(), x, y, net, layer_of(layer)));
                }
            }
            _ => {}
        }
    }
    let total = pins.len() as i128;
    let (y_min, y_max) = outline
        .iter()
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &(_, y)| {
            (lo.min(y), hi.max(y))
        });
    for i in 0..parts.len() {
        let name = parts[i].part.name.clone();
        let start = parts[i].pin_offset;
        let end = parts.get(i + 1).map_or(total, |next| next.pin_offset);
        let owner = &parts[i].part;
        let mirror = y_min < y_max
            && start >= 0
            && end >= start
            && end <= total
            && reflected_neutral_pads(owner, &pins[start as usize..end as usize], y_min + y_max);
        board.set_part(parts[i].part.clone());
        let mut index = start;
        while index < end.min(total) {
            let &(x, raw_y, net, raw_layer) = py_index(&pins, index)?;
            let y = if mirror && raw_layer == 0 {
                y_min + y_max - raw_y
            } else {
                raw_y
            };
            let layer = if raw_layer == 0 {
                owner.layer
            } else {
                layer_of(raw_layer)
            };
            let number = (index - start + 1).to_string();
            let net = nets.get(&net).map_or("", String::as_str);
            board.add_pin(Pin::circle(
                &name,
                &number,
                net,
                x,
                y,
                layer,
                18.0,
                number == "1",
            ));
            index += 1;
        }
    }
    for (probe, x, y, net, layer) in nails {
        let net_name = nets.get(&net).cloned().unwrap_or_default();
        board.test_points.push(TestPoint {
            name: format!("TP_{probe}"),
            net_name,
            x,
            y,
            layer,
            radius: 12.0,
        });
    }
    board.outline_from_points(&outline);
    Ok(())
}

fn parse_toptest(lines: &[&str], board: &mut Board) {
    let mut block = 0;
    let mut outline = Vec::new();
    let mut parts: Vec<(String, Layer)> = Vec::new();
    let mut pins: Vec<(f64, f64, i128, i128, String)> = Vec::new();
    let mut nails: Vec<(i128, f64, f64, Layer, String)> = Vec::new();
    let mut nail_nets: HashMap<i128, String> = HashMap::new();
    for line in lines {
        let line = strip(line);
        if line.is_empty() {
            continue;
        }
        let next = match line {
            "str_length:" => Some(1),
            "var_data:" => Some(2),
            "Format:" | "format:" => Some(3),
            "Parts:" | "Pins1:" => Some(4),
            "Pins:" | "Pins2:" => Some(5),
            "Nails:" => Some(6),
            _ => None,
        };
        if let Some(next) = next {
            block = next;
            continue;
        }
        let t = split(line);
        match block {
            3 if t.len() >= 2 => {
                if let (Some(x), Some(y)) = (float(t[0]), float(t[1])) {
                    outline.push((x, y));
                }
            }
            4 if t.len() >= 2 => {
                if let Some(kind) = int(t[1]) {
                    let layer = if kind == 1 || (4..8).contains(&kind) {
                        Layer::Top
                    } else if kind == 2 || kind >= 8 {
                        Layer::Bottom
                    } else {
                        Layer::Top
                    };
                    parts.push((t[0].to_owned(), layer));
                }
            }
            5 if t.len() >= 4 => {
                if let (Some(x), Some(y), Some(probe), Some(part)) =
                    (float(t[0]), float(t[1]), int(t[2]), int(t[3]))
                {
                    pins.push((
                        x,
                        y,
                        probe,
                        part - 1,
                        t.get(4).copied().unwrap_or("").to_owned(),
                    ));
                }
            }
            6 if t.len() >= 4 => {
                if let (Some(probe), Some(x), Some(y), Some(side)) =
                    (int(t[0]), float(t[1]), float(t[2]), int(t[3]))
                {
                    let net = t.get(4).copied().unwrap_or("").to_owned();
                    if !net.is_empty() {
                        nail_nets.insert(probe, net.clone());
                    }
                    nails.push((probe, x, y, layer_of(side), net));
                }
            }
            _ => {}
        }
    }
    for (name, layer) in &parts {
        if !board.parts.contains_key(name) {
            board.set_part(Part::new(name.clone(), *layer));
        }
    }
    let mut counters: HashMap<String, usize> = HashMap::new();
    for (x, y, probe, part_index, net) in pins {
        let (name, layer) = usize::try_from(part_index)
            .ok()
            .and_then(|i| parts.get(i))
            .map_or(("UNK".to_owned(), Layer::Top), |(n, l)| (n.clone(), *l));
        let counter = counters.entry(name.clone()).or_default();
        *counter += 1;
        let number = counter.to_string();
        let net = if net.is_empty() {
            nail_nets.get(&probe).cloned().unwrap_or_default()
        } else {
            net
        };
        let pin_one = *counter == 1;
        board.add_pin(Pin::circle(
            &name, &number, &net, x, y, layer, 18.0, pin_one,
        ));
    }
    for (probe, x, y, layer, net_name) in nails {
        board.test_points.push(TestPoint {
            name: format!("TP_{probe}"),
            net_name,
            x,
            y,
            layer,
            radius: 12.0,
        });
    }
    board.outline_from_points(&outline);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_pins_follow_owner_frame_only_with_unambiguous_evidence() {
        let src = "BRDOUT: 5 1100 1200\n100 200\n1100 200\n1100 1200\n100 1200\n100 200\nNETS: 1\n1 VCC\nPARTS: 3\nJ1 260 1040 200 1000 0 1\nJ2 300 500 320 520 2 1\nJ3 400 600 420 620 4 2\nPINS: 6\n200 1000 1 1\n260 360 1 0\n300 500 1 0\n320 520 1 1\n400 600 1 2\n420 620 1 0\n";
        let mut board = Board::default();
        parse_quanta(&splitlines(src), &mut board).unwrap();
        board.finalize();
        assert_eq!(
            (board.parts["J1"].min_y, board.parts["J1"].max_y),
            (1000., 1040.)
        );
        assert_eq!((board.pins[1].x, board.pins[1].y), (260., 1040.));
        assert_eq!((board.pins[2].y, board.pins[5].y), (500., 620.));
        assert_eq!(board.pins[5].layer, Layer::Bottom);
        assert_eq!(board.nets["VCC"].pins.len(), 6);
        assert_eq!((board.min_y, board.max_y), (150., 1250.));
        let p = &board.parts["J1"];
        assert!(!reflected_neutral_pads(
            p,
            &[(200., 1000., 1, 0), (260., 360., 1, 0)],
            1400.
        ));
        assert!(!reflected_neutral_pads(p, &[(900., 360., 1, 0)], 1400.));
    }

    #[test]
    fn encoded_header_round_trip_and_toptest_layout() {
        let plain = b"str_length:\nParts:\nU1 1\nR1 9\nPins:\n10 20 5 1\n30 40 6 2 VCC\nNails:\n5 10 20 1 GND\n";
        let encoded: Vec<u8> = plain
            .iter()
            .map(|&b| {
                if matches!(b, 10 | 13 | 0) {
                    b
                } else {
                    (!b).rotate_right(2)
                }
            })
            .collect();
        let mut raw = ENCODED_HEADER.to_vec();
        raw.extend(encoded);
        assert!(decode_brd_data(&raw).ends_with("GND\n"));
        let lines = splitlines(std::str::from_utf8(plain).unwrap());
        let mut board = Board::default();
        parse_toptest(&lines, &mut board);
        assert_eq!(board.pins[0].net_name, "GND");
        assert_eq!(board.pins[1].layer, Layer::Bottom);
        assert_eq!(board.test_points[0].name, "TP_5");
    }
}
