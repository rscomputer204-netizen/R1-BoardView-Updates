//! Port of `app/parsers/bdv_parser.py` (Honhan BoardView, plain or encrypted).
use super::pytext::{float, latin1, split, splitlines, strip};
use crate::models::{Board, Layer, Part, Pin, TestPoint};

pub fn decode_bdv_data(raw: &[u8]) -> String {
    if let Ok(plain) = std::str::from_utf8(raw)
        && (plain.contains("<<format.asc>>") || plain.contains("<<pins.asc>>"))
    {
        return plain.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut count: i32 = 160;
    let mut i = 0;
    while i < raw.len() {
        let b = raw[i];
        if b == 13 && raw.get(i + 1) == Some(&10) {
            out.push_str("\r\n");
            count += 1;
            if count > 285 {
                count = 159;
            }
            i += 2;
            continue;
        } else if b == 10 || b == 13 {
            out.push(char::from(b));
            i += 1;
            continue;
        }
        out.push(char::from(((count - i32::from(b)) & 0xFF) as u8));
        i += 1;
    }
    if out.contains("<<format.asc>>") || out.contains("<<pins.asc>>") || out.contains("Part ") {
        return out;
    }
    latin1(raw)
}

fn scale(v: f64) -> f64 {
    if v.abs() < 500.0 { v * 1000.0 } else { v }
}

pub fn parse(path: &std::path::Path, name: String) -> Result<Board, String> {
    let raw = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = decode_bdv_data(&raw);
    let mut board = Board::new(path.to_string_lossy(), name);
    let mut block = "";
    let mut current: Option<(String, Layer)> = None;
    let mut format_points = Vec::new();

    for line in splitlines(&text) {
        let line = strip(line);
        if line.is_empty() {
            continue;
        }
        if line.starts_with("<<format.asc>>") {
            block = "FORMAT";
            continue;
        } else if line.starts_with("<<pins.asc>>") {
            block = "PINS";
            continue;
        } else if line.starts_with("<<nails.asc>>") {
            block = "NAILS";
            continue;
        }
        let tokens = split(line);
        if tokens.is_empty() {
            continue;
        }
        match block {
            "FORMAT" => {
                if tokens.len() >= 2
                    && let (Some(x), Some(y)) = (float(tokens[0]), float(tokens[1]))
                {
                    format_points.push((scale(x), scale(y)));
                }
            }
            "PINS" => {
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
            "NAILS" => {
                let t: Vec<&str> = tokens.iter().copied().filter(|&t| t != ".").collect();
                if t.len() >= 4
                    && let (Some(x), Some(y)) = (float(t[1]), float(t[2]))
                {
                    let mut bottom = false;
                    let mut net = "";
                    for &item in &t[3..] {
                        if item == "(T)" || item == "(B)" {
                            bottom = item == "(B)";
                        } else if net.is_empty()
                            && !["0", "1", "2", "3", "4", "5", "GRID"].contains(&item)
                        {
                            net = item;
                        }
                    }
                    board.test_points.push(TestPoint {
                        name: format!("TP_{}", t[0]),
                        net_name: net.to_owned(),
                        x: scale(x),
                        y: scale(y),
                        layer: if bottom { Layer::Bottom } else { Layer::Top },
                        radius: 12.0,
                    });
                }
            }
            _ => {}
        }
    }
    board.outline_from_points(&format_points);
    board.finalize();
    Ok(board)
}

#[cfg(test)]
mod tests {
    #[test]
    fn sample_board_matches_python_counts() {
        let path = std::path::Path::new("samples/test_sample.bdv");
        let board = super::parse(path, "test_sample.bdv".into()).unwrap();
        assert_eq!(board.parts.len(), 3);
        assert_eq!(board.pins.len(), 8);
        assert_eq!(board.nets.len(), 5);
        assert_eq!(board.outlines.len(), 4);
        assert_eq!(board.test_points.len(), 2);
        assert!(board.nets["VCC"].is_power);
        assert!(board.nets["GND"].is_ground);
        assert_eq!(board.parts.keys().collect::<Vec<_>>(), ["U1", "R1", "C1"]);
        assert_eq!(
            (board.min_x, board.max_x),
            (-50.0, 150_000.0 + 50.0) // fit the outline even when parts occupy only its middle
        );
    }
}
