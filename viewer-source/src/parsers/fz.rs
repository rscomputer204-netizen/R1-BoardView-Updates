//! Port of `app/parsers/fz_parser.py` (Fabmaster .fz / .f2b, zlib or plain).
use super::pytext::{float, int, latin1, split, splitlines, strip};
use crate::models::{Board, Layer, OutlineSegment, Part, Pin, TestPoint};
use std::collections::HashMap;

/// Python `zlib.decompress`: a complete zlib stream is required, trailing bytes are ignored.
pub fn zlib_decompress(data: &[u8]) -> Option<Vec<u8>> {
    let mut inflater = flate2::Decompress::new(true);
    let mut out = Vec::with_capacity(data.len() * 4 + 64);
    loop {
        let consumed = inflater.total_in() as usize;
        let status = inflater
            .decompress_vec(&data[consumed..], &mut out, flate2::FlushDecompress::None)
            .ok()?;
        match status {
            flate2::Status::StreamEnd => return Some(out),
            _ if out.len() == out.capacity() => out.reserve(out.capacity().max(4096)),
            _ if inflater.total_in() as usize >= data.len() => return None,
            flate2::Status::BufError => return None,
            flate2::Status::Ok => {}
        }
    }
}

pub fn decode(data: &[u8]) -> String {
    let mut text = String::new();
    if data.len() > 4
        && matches!(&data[4..6], [0x78, 0x9c] | [0x78, 0x01] | [0x78, 0xda])
        && let Some(raw) = zlib_decompress(&data[4..])
    {
        text = latin1(&raw);
    }
    if text.is_empty()
        && let Some(raw) = zlib_decompress(data)
    {
        text = latin1(&raw);
    }
    if text.is_empty() {
        text = String::from_utf8_lossy(data).into_owned();
    }
    text
}

pub fn parse(path: &std::path::Path, name: String) -> Result<Board, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = decode(&data);
    let lines = splitlines(&text);
    let mut board = Board::new(path.to_string_lossy(), name);
    if lines.iter().take(20).any(|l| l.starts_with("A!")) {
        parse_fabmaster(&lines, &mut board);
    } else {
        parse_legacy(&lines, &mut board);
    }
    board.finalize();
    Ok(board)
}

fn position(header: &[String], name: &str) -> Option<usize> {
    header.iter().position(|h| h == name)
}

/// `float(cols[i]) if i is valid and cols[i] else default`, with ValueError as `Err`.
fn optional_float(cols: &[&str], index: Option<usize>, default: f64) -> Result<f64, ()> {
    match index.and_then(|i| cols.get(i)).filter(|s| !s.is_empty()) {
        Some(value) => float(value).ok_or(()),
        None => Ok(default),
    }
}

fn column<'a>(cols: &[&'a str], index: Option<usize>) -> &'a str {
    index.and_then(|i| cols.get(i)).copied().unwrap_or("")
}

fn parse_fabmaster(lines: &[&str], board: &mut Board) {
    let mut header: Vec<String> = Vec::new();
    let mut layers: HashMap<String, Layer> = HashMap::new();
    for line in lines {
        let line = strip(line);
        if line.is_empty() {
            continue;
        }
        if line.starts_with("A!") {
            header = line.split('!').map(|c| strip(c).to_uppercase()).collect();
            continue;
        }
        if !line.starts_with("S!") || header.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('!').map(strip).collect();
        let has = |name: &str| position(&header, name).is_some();
        if has("REFDES") && has("SYM_MIRROR") {
            let _ = (|| -> Result<(), ()> {
                let refdes = column(&cols, position(&header, "REFDES"));
                if refdes.is_empty() {
                    return Ok(());
                }
                let mirror = cols
                    .get(position(&header, "SYM_MIRROR").unwrap_or(usize::MAX))
                    .map_or("NO".into(), |s| s.to_uppercase());
                let layer = if mirror == "YES" {
                    Layer::Bottom
                } else {
                    Layer::Top
                };
                let rotation = optional_float(&cols, position(&header, "SYM_ROTATE"), 0.0)?;
                let x = optional_float(&cols, position(&header, "SYM_X"), 0.0)?;
                let y = optional_float(&cols, position(&header, "SYM_Y"), 0.0)?;
                layers.insert(refdes.to_owned(), layer);
                if !board.parts.contains_key(refdes) {
                    let mut part = Part::new(refdes, layer);
                    (part.x, part.y, part.rotation) = (x, y, rotation);
                    board.set_part(part);
                }
                Ok(())
            })();
        } else if has("PIN_NUMBER") && has("PIN_X") && has("PIN_Y") {
            let _ = (|| -> Result<(), ()> {
                let refdes = column(&cols, position(&header, "REFDES"));
                let number = column(&cols, position(&header, "PIN_NUMBER"));
                let net = column(&cols, position(&header, "NET_NAME"));
                let x = optional_float(&cols, position(&header, "PIN_X"), 0.0)?;
                let y = optional_float(&cols, position(&header, "PIN_Y"), 0.0)?;
                let mut radius = optional_float(&cols, position(&header, "RADIUS"), 20.0)?;
                if radius <= 0.0 {
                    radius = 20.0;
                }
                let layer = layers.get(refdes).copied().unwrap_or(Layer::Top);
                let size = if 15.0 > radius * 2.0 {
                    15.0
                } else {
                    radius * 2.0
                };
                let shown = if number.is_empty() { "1" } else { number };
                let pin_one = number == "1" || number == "A1";
                board.add_pin(Pin::circle(refdes, shown, net, x, y, layer, size, pin_one));
                Ok(())
            })();
        } else if has("VIAID") && has("VIAX") {
            let _ = (|| -> Result<(), ()> {
                let id = position(&header, "VIAID").ok_or(())?;
                let vx = position(&header, "VIAX").ok_or(())?;
                let vy = position(&header, "VIAY").ok_or(())?;
                let name = column(&cols, Some(id));
                let x = optional_float(&cols, Some(vx), 0.0)?;
                let y = optional_float(&cols, Some(vy), 0.0)?;
                let net = column(&cols, position(&header, "NETNAME"));
                let side = match position(&header, "SYM_LAYER").and_then(|i| cols.get(i)) {
                    Some(value) => value.to_uppercase(),
                    None => "TOP".into(),
                };
                let layer = if side.contains("BOT") {
                    Layer::Bottom
                } else {
                    Layer::Top
                };
                let name = if name.is_empty() { "VIA" } else { name };
                board.test_points.push(TestPoint {
                    name: name.into(),
                    net_name: net.into(),
                    x,
                    y,
                    layer,
                    radius: 12.0,
                });
                Ok(())
            })();
        } else if has("SUBCLASS") && has("GRAPHIC_DATA_1") {
            let _ = (|| -> Result<(), ()> {
                let subclass = column(&cols, position(&header, "SUBCLASS")).to_uppercase();
                if subclass.contains("OUTLINE")
                    || subclass.contains("BOARD")
                    || subclass.contains("EDGE")
                {
                    let value = |name: &str| -> Result<f64, ()> {
                        let index = position(&header, name).ok_or(())?;
                        float(cols.get(index).ok_or(())?).ok_or(())
                    };
                    let (x1, y1, x2, y2) = (
                        value("GRAPHIC_DATA_1")?,
                        value("GRAPHIC_DATA_2")?,
                        value("GRAPHIC_DATA_3")?,
                        value("GRAPHIC_DATA_4")?,
                    );
                    board.outlines.push(OutlineSegment { x1, y1, x2, y2 });
                }
                Ok(())
            })();
        }
    }
}

fn parse_legacy(lines: &[&str], board: &mut Board) {
    let mut section = String::new();
    for line in lines {
        let line = strip(line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('{') && line.ends_with('}') {
            let inner = if line.len() >= 2 {
                &line[1..line.len() - 1]
            } else {
                ""
            };
            section = strip(inner).to_uppercase();
            continue;
        }
        let t = split(line);
        if section == "OUTLINE" && t.len() >= 4 {
            if let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                (float(t[0]), float(t[1]), float(t[2]), float(t[3]))
            {
                board.outlines.push(OutlineSegment { x1, y1, x2, y2 });
            }
        } else if section == "PINS" && t.len() >= 6 {
            let parsed = (|| {
                let x = float(t[3])?;
                let y = float(t[4])?;
                let layer = if int(t[5])? == 2 {
                    Layer::Bottom
                } else {
                    Layer::Top
                };
                let w = if t.len() > 6 { float(t[6])? } else { 18.0 };
                let h = if t.len() > 7 { float(t[7])? } else { 18.0 };
                Some((x, y, layer, w, h))
            })();
            if let Some((x, y, layer, w, h)) = parsed {
                let mut pin = Pin::circle(
                    t[0],
                    t[1],
                    t[2],
                    x,
                    y,
                    layer,
                    w,
                    t[1] == "1" || t[1] == "A1",
                );
                pin.height = h;
                board.add_pin(pin);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zlib_accepts_trailing_bytes_and_rejects_truncation() {
        use std::io::Write;
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder
            .write_all(b"A!REFDES!SYM_MIRROR!\nS!U1!YES!\n")
            .unwrap();
        let packed = encoder.finish().unwrap();
        let mut with_tail = packed.clone();
        with_tail.extend_from_slice(b"junk");
        assert_eq!(
            zlib_decompress(&with_tail).unwrap(),
            b"A!REFDES!SYM_MIRROR!\nS!U1!YES!\n"
        );
        assert!(zlib_decompress(&packed[..packed.len() - 3]).is_none());
        let mut framed = vec![0, 0, 0, 0];
        framed.extend(&packed);
        let mut board = Board::default();
        let text = decode(&framed);
        parse_fabmaster(&splitlines(&text), &mut board);
        assert_eq!(board.parts["U1"].layer, Layer::Bottom);
    }
}
