//! Port of `app/parsers/tvw_parser.py` (TeboView production binary).
pub mod cipher;
pub mod walker;

use crate::models::{Board, Layer, Part, Pin, TestPoint};
use crate::parsers::pytext::latin1;
use indexmap::IndexMap;
use memchr::memmem;
use std::collections::{HashMap, HashSet};
use walker::{ComponentRecord, PinRecord};

/// `extract_tvw_net_names`: the validated (count, count) string table before "\x03GND".
pub fn extract_net_names(buf: &[u8]) -> Vec<String> {
    let Some(gnd) = memmem::find(buf, b"\x03GND") else {
        return Vec::new();
    };
    let u32_at = |o: usize| {
        buf.get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    for offset in gnd.saturating_sub(65_536)..gnd {
        let (Some(c1), Some(c2)) = (u32_at(offset), u32_at(offset + 4)) else {
            continue;
        };
        if c1 != c2 || !(10..=50_000).contains(&c1) {
            continue;
        }
        let mut cursor = offset + 8;
        let mut valid = true;
        for _ in 0..c1.min(5) {
            if cursor >= buf.len() {
                valid = false;
                break;
            }
            let n = usize::from(buf[cursor]);
            if n == 0
                || n > 120
                || cursor + 1 + n > buf.len()
                || !buf[cursor + 1..cursor + 1 + n]
                    .iter()
                    .all(|b| (32..=126).contains(b))
            {
                valid = false;
                break;
            }
            cursor += 1 + n;
        }
        if !valid {
            continue;
        }
        let mut cursor = offset + 8;
        let mut names = Vec::new();
        for _ in 0..c1 {
            if cursor >= buf.len() {
                break;
            }
            let n = usize::from(buf[cursor]);
            names.push(latin1(&buf[cursor + 1..(cursor + 1 + n).min(buf.len())]));
            cursor += 1 + n;
        }
        if names.iter().any(|n| n == "GND") {
            return names;
        }
    }
    Vec::new()
}

fn net_for(names: &[String], pin: &PinRecord) -> String {
    let raw = names
        .get(pin.part_index as usize)
        .map_or("", String::as_str);
    if raw.starts_with("NC_") || pin.part_index == 65_535 {
        String::new()
    } else {
        raw.to_owned()
    }
}

fn is_bottom_name(name: &str) -> bool {
    let upper = name.to_uppercase();
    upper.contains("BOTTOM") || upper.starts_with("BOT")
}

fn centroid_distance(pins: &[&PinRecord], cx: i32, cy: i32) -> f64 {
    if pins.is_empty() {
        return f64::INFINITY;
    }
    let count = pins.len() as f64;
    let ax = pins.iter().map(|p| f64::from(p.x)).sum::<f64>() / count;
    let ay = pins.iter().map(|p| f64::from(p.y)).sum::<f64>() / count;
    (ax - f64::from(cx)).powi(2) + (ay - f64::from(cy)).powi(2)
}

fn pick<'a>(c: &ComponentRecord, pins: &'a [PinRecord]) -> Vec<&'a PinRecord> {
    c.pins
        .iter()
        .filter_map(|cp| pins.get((cp.pad_index / 8) as usize))
        .collect()
}

fn floor_cell(v: f64) -> i64 {
    (v / 500.0).floor() as i64
}

pub fn parse(path: &std::path::Path, name: String) -> Result<Board, String> {
    let buf = std::fs::read(path).map_err(|e| e.to_string())?;
    let tvw = walker::parse(&buf)?;
    let mut board = Board::new(path.to_string_lossy(), name);
    let mut net_names = extract_net_names(&buf);
    if net_names.is_empty() {
        net_names = tvw.net_names.clone();
    }
    let top = tvw
        .layers
        .iter()
        .find(|l| l.name.to_uppercase().contains("TOP"));
    let bottom = tvw.layers.iter().find(|l| is_bottom_name(&l.name));
    let top_pins: &[PinRecord] = top.map_or(&[], |l| &l.pins);
    let bottom_pins: &[PinRecord] = bottom.map_or(&[], |l| &l.pins);
    let mut claimed_top: HashSet<usize> = HashSet::new();
    let mut claimed_bottom: HashSet<usize> = HashSet::new();

    // Group by refdes, preferring the record with more pins (Python dict order is kept).
    let mut components: IndexMap<&str, &ComponentRecord> = IndexMap::new();
    for c in tvw.components.iter().filter(|c| !c.refdes.is_empty()) {
        match components.get_mut(c.refdes.as_str()) {
            Some(existing) if c.pins.len() > existing.pins.len() => *existing = c,
            Some(_) => {}
            None => {
                components.insert(c.refdes.as_str(), c);
            }
        }
    }

    // PASS A: components with explicit pin lists.
    for (&refdes, c) in &components {
        if c.pins.is_empty() {
            continue;
        }
        let use_bottom = centroid_distance(&pick(c, bottom_pins), c.cx, c.cy)
            < centroid_distance(&pick(c, top_pins), c.cx, c.cy);
        let (layer, candidates, claimed) = if use_bottom {
            (Layer::Bottom, bottom_pins, &mut claimed_bottom)
        } else {
            (Layer::Top, top_pins, &mut claimed_top)
        };
        let mut part = Part::new(refdes, layer);
        part.x = f64::from(c.cx) / 100.0;
        part.y = f64::from(c.cy) / 100.0;
        part.rotation = f64::from(c.rotation);
        part.part_type = c.kind.to_string();
        part.value = c.value.clone();
        board.set_part(part);
        for cp in &c.pins {
            let index = (cp.pad_index / 8) as usize;
            let Some(p) = candidates.get(index) else {
                continue;
            };
            claimed.insert(index);
            let size = |a: i32, b: i32| {
                let v = if p.has_pad_bbox {
                    (f64::from(b) - f64::from(a)).abs() / 100.0
                } else {
                    14.0
                };
                if 10.0 > v { 10.0 } else { v }
            };
            let number = if cp.name.is_empty() {
                cp.pin_index.to_string()
            } else {
                cp.name.clone()
            };
            let mut pin = Pin::circle(
                refdes,
                &number,
                &net_for(&net_names, p),
                f64::from(p.x) / 100.0,
                f64::from(p.y) / 100.0,
                layer,
                size(p.pad_dx1, p.pad_dx2),
                cp.pin_index == 1 || cp.name == "1" || cp.name == "A1",
            );
            pin.height = size(p.pad_dy1, p.pad_dy2);
            board.add_pin(pin);
        }
        // Python computes a tighter box here, but finalize() replaces it for every part with pins.
    }

    // PASS B: remaining components, matched spatially through a 500-unit grid.
    type Candidate<'a> = (f64, f64, f64, f64, &'a str, f64, f64);
    let mut grid: HashMap<(i64, i64, Layer), Vec<Candidate>> = HashMap::new();
    for (&refdes, c) in &components {
        if board.parts.get(refdes).is_some_and(|p| !p.pins.is_empty()) {
            continue;
        }
        let layer = if c.kind & 1 == 1 {
            Layer::Top
        } else {
            Layer::Bottom
        };
        let (x1, y1) = (f64::from(c.bbox_x1) / 100.0, f64::from(c.bbox_y1) / 100.0);
        let (x2, y2) = (f64::from(c.bbox_x2) / 100.0, f64::from(c.bbox_y2) / 100.0);
        let (min_x, min_y, max_x, max_y) = (x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2));
        let (cx, cy) = (f64::from(c.cx) / 100.0, f64::from(c.cy) / 100.0);
        let mut part = Part::new(refdes, layer);
        (part.x, part.y, part.rotation) = (cx, cy, f64::from(c.rotation));
        (part.min_x, part.min_y, part.max_x, part.max_y) = (min_x, min_y, max_x, max_y);
        part.part_type = c.kind.to_string();
        part.value = c.value.clone();
        board.set_part(part);
        for gx in floor_cell(min_x) - 1..floor_cell(max_x) + 2 {
            for gy in floor_cell(min_y) - 1..floor_cell(max_y) + 2 {
                grid.entry((gx, gy, layer))
                    .or_default()
                    .push((min_x, min_y, max_x, max_y, refdes, cx, cy));
            }
        }
    }

    // Unclaimed pads become pins of a nearby part, or test points.
    for layer_record in &tvw.layers {
        let bottom = is_bottom_name(&layer_record.name);
        let layer = if bottom { Layer::Bottom } else { Layer::Top };
        let claimed = if bottom {
            &claimed_bottom
        } else {
            &claimed_top
        };
        for (index, p) in layer_record.pins.iter().enumerate() {
            if claimed.contains(&index) {
                continue;
            }
            let (px, py) = (f64::from(p.x) / 100.0, f64::from(p.y) / 100.0);
            let net = net_for(&net_names, p);
            let mut best = "";
            let mut best_distance = f64::INFINITY;
            for &(x1, y1, x2, y2, refdes, cx, cy) in grid
                .get(&(floor_cell(px), floor_cell(py), layer))
                .map_or(&[][..], Vec::as_slice)
            {
                if x1 - 35.0 <= px && px <= x2 + 35.0 && y1 - 35.0 <= py && py <= y2 + 35.0 {
                    let distance = (px - cx).powi(2) + (py - cy).powi(2);
                    if distance < best_distance {
                        best_distance = distance;
                        best = refdes;
                    }
                }
            }
            if best.is_empty() {
                board.test_points.push(TestPoint {
                    name: format!("TP_{}", index + 1),
                    net_name: net,
                    x: px,
                    y: py,
                    layer,
                    radius: 3.0,
                });
            } else {
                let number = (board.parts[best].pins.len() + 1).to_string();
                let pin_one = number == "1";
                board.add_pin(Pin::circle(
                    best, &number, &net, px, py, layer, 12.0, pin_one,
                ));
            }
        }
    }
    board.finalize();
    Ok(board)
}
