//! Port of `app/parsers/asc_parser.py` (pins.asc style and PADS ASCII).
use super::pytext::{file_text, float, is_digit, readlines, split, strip};
use crate::models::{Board, Layer, Part, Pin};

pub fn parse(path: &std::path::Path, name: String) -> Result<Board, String> {
    let text = file_text(path)?;
    let lines = readlines(&text);
    let mut board = Board::new(path.to_string_lossy(), name);
    let is_pads = lines.iter().take(30).any(|l| {
        let l = strip(l);
        l.starts_with('*') || l.starts_with("!PADS")
    });
    if is_pads {
        parse_pads(&lines, &mut board);
    } else {
        parse_pins(&lines, &mut board);
    }
    board.finalize();
    Ok(board)
}

fn scale(v: f64) -> f64 {
    if v.abs() < 500.0 { v * 1000.0 } else { v }
}

fn parse_pins(lines: &[&str], board: &mut Board) {
    let mut current: Option<(String, Layer)> = None;
    for line in lines {
        let line = strip(line);
        if line.is_empty() {
            continue;
        }
        let tokens = split(line);
        if line.starts_with("Part ") {
            let name = tokens.get(1).copied().unwrap_or("UNK").to_owned();
            let loc = tokens.get(2).map_or("(T)".to_owned(), |t| t.to_uppercase());
            let layer = if loc.contains("(B)") {
                Layer::Bottom
            } else {
                Layer::Top
            };
            board.set_part(Part::new(name.clone(), layer));
            current = Some((name, layer));
        } else if let Some((part, layer)) = &current
            && tokens.len() >= 5
            && let (Some(x), Some(y)) = (float(tokens[2]), float(tokens[3]))
        {
            let number = tokens[1];
            let net = tokens.get(5).copied().unwrap_or("");
            let pin_one = number == "1" || number == "A1";
            board.add_pin(Pin::circle(
                part,
                number,
                net,
                scale(x),
                scale(y),
                *layer,
                18.0,
                pin_one,
            ));
        }
    }
}

fn parse_pads(lines: &[&str], board: &mut Board) {
    let mut section = String::new();
    let mut signal = String::new();
    for line in lines {
        let line = strip(line);
        if line.is_empty() {
            continue;
        }
        if line.starts_with('*') && !line.starts_with("*SIGNAL*") {
            section = line.to_uppercase();
            continue;
        }
        let tokens = split(line);
        if tokens.is_empty() {
            continue;
        }
        if section == "*PART*" {
            let mut part = Part::new(tokens[0], Layer::Top);
            if tokens.len() >= 5 {
                // Python assigns x before parsing y, so a bad y keeps x.
                if let Some(x) = float(tokens[2]) {
                    part.x = x;
                    if let Some(y) = float(tokens[3]) {
                        part.y = y;
                        let side = tokens[tokens.len() - 1].to_uppercase();
                        if side == "B" || side == "BOTTOM" {
                            part.layer = Layer::Bottom;
                        }
                    }
                }
            }
            board.set_part(part);
        } else if section == "*NET*" {
            if tokens[0].to_uppercase() == "*SIGNAL*" {
                signal = tokens.get(1).copied().unwrap_or("").to_owned();
            } else if !signal.is_empty() {
                for node in tokens {
                    let Some((part_name, number)) = node.split_once('.') else {
                        continue;
                    };
                    let part = board
                        .parts
                        .entry(part_name.to_owned())
                        .or_insert_with(|| Part::new(part_name, Layer::Top));
                    let offset = if is_digit(number) {
                        float(number).unwrap_or(1.0)
                    } else {
                        1.0
                    };
                    let pin = Pin::circle(
                        part_name,
                        number,
                        &signal,
                        part.x + offset * 20.0,
                        part.y,
                        part.layer,
                        18.0,
                        number == "1",
                    );
                    board.add_pin(pin);
                }
            }
        }
    }
}
