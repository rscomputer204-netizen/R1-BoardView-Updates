//! Port of `app/parsers/cst_parser.py` (Compal CST: part names and sides only).
use super::pytext::latin1;
use crate::models::{Board, Layer, Part};

pub fn parse(path: &std::path::Path, name: String) -> Result<Board, String> {
    let buf = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut board = Board::new(path.to_string_lossy(), name);
    if buf.len() < 16 {
        // Python returns before finalize(), leaving zero bounds.
        return Ok(board);
    }
    let u16_at = |o: usize| {
        buf.get(o..o + 2)
            .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
    };
    // Any short read ends the part list, like Python's blanket `except`.
    let _ = (|| -> Option<()> {
        let count = u16_at(0)?;
        let mut offset = 2 + 4;
        let section = u16_at(offset)?;
        offset += 2 + section;
        for _ in 0..count {
            if offset >= buf.len() {
                break;
            }
            let length = usize::from(buf[offset]);
            offset += 1;
            let raw = buf.get(offset..(offset + length).min(buf.len()))?;
            let name = latin1(raw).trim_end_matches('\0').to_owned();
            offset += length + 4;
            let layer = if *buf.get(offset)? == 0x01 {
                Layer::Bottom
            } else {
                Layer::Top
            };
            offset += 1;
            board.set_part(Part::new(name, layer));
        }
        Some(())
    })();
    board.finalize();
    Ok(board)
}
