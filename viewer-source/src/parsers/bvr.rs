//! Port of `app/parsers/bvr_parser.py` (BoardView R .bvr / .bvr3).
use super::pytext::{file_text, float, is_digit, readlines, split, strip};
use crate::models::{Board, Layer, Part, Pin, TestPoint};

fn scale_small(v: f64) -> f64 {
    if v > 10.0 { v } else { v * 1000.0 }
}

pub fn parse(path: &std::path::Path, name: String) -> Result<Board, String> {
    let text = file_text(path)?;
    let mut board = Board::new(path.to_string_lossy(), name);
    let mut block = "";
    let mut current: Option<(String, Layer)> = None;
    let mut outline = Vec::new();
    for line in readlines(&text) {
        let line = strip(line);
        if line.is_empty() {
            continue;
        }
        if line.starts_with("<<Layout>>") {
            block = "LAYOUT";
            continue;
        } else if line.starts_with("<<Pin>>") {
            block = "PIN";
            continue;
        } else if line.starts_with("<<Nail>>") {
            block = "NAIL";
            continue;
        }
        let tokens = split(line);
        if tokens.is_empty() {
            continue;
        }
        match block {
            "LAYOUT" => {
                let cleaned = line.replace(',', " ");
                let parts = split(&cleaned);
                if parts.len() >= 2
                    && let (Some(x), Some(y)) = (float(parts[0]), float(parts[1]))
                {
                    let scale = |v: f64| if v.abs() < 500.0 { v * 1000.0 } else { v };
                    outline.push((scale(x), scale(y)));
                }
            }
            "PIN" => {
                let location = tokens.iter().find(|&&t| t == "(T)" || t == "(B)");
                if let Some(&location) = location
                    && tokens.len() <= 3
                {
                    let name = if tokens[0].to_lowercase() == "part" {
                        tokens[1]
                    } else {
                        tokens[0]
                    };
                    let layer = if location == "(B)" {
                        Layer::Bottom
                    } else {
                        Layer::Top
                    };
                    board.set_part(Part::new(name, layer));
                    current = Some((name.to_owned(), layer));
                } else if let Some((part, layer)) = &current
                    && tokens.len() >= 4
                {
                    let number = if !is_digit(&tokens[1].replace('.', "")) {
                        tokens[1]
                    } else {
                        tokens[0]
                    };
                    let mut floats = Vec::new();
                    let mut net = "";
                    for &token in &tokens {
                        match float(token) {
                            Some(v) => floats.push(v),
                            None if token != "(T)" && token != "(B)" && net.is_empty() => {
                                net = token
                            }
                            None => {}
                        }
                    }
                    if floats.len() >= 2 {
                        let pin_one = number == "1" || number == "A1";
                        let pin = Pin::circle(
                            part,
                            number,
                            net,
                            scale_small(floats[0]),
                            scale_small(floats[1]),
                            *layer,
                            18.0,
                            pin_one,
                        );
                        board.add_pin(pin);
                    }
                }
            }
            "NAIL" => {
                let mut floats = Vec::new();
                let mut net = "";
                let mut bottom = false;
                for &token in &tokens {
                    if token == "(T)" || token == "(B)" {
                        bottom = token == "(B)";
                    } else if let Some(v) = float(token) {
                        floats.push(v);
                    } else if net.is_empty() {
                        net = token;
                    }
                }
                if floats.len() >= 2 {
                    board.test_points.push(TestPoint {
                        name: "TP".into(),
                        net_name: net.to_owned(),
                        x: scale_small(floats[0]),
                        y: scale_small(floats[1]),
                        layer: if bottom { Layer::Bottom } else { Layer::Top },
                        radius: 12.0,
                    });
                }
            }
            _ => {}
        }
    }
    board.outline_from_points(&outline);
    board.finalize();
    Ok(board)
}
