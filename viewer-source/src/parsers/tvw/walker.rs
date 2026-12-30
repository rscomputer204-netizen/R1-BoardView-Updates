//! Port of `tvw_engine/walker.py` (pure Python path), limited to the records
//! that `tvw_parser.py` consumes: layers with pin records, component records
//! and the trailing network names. Sections that only move the cursor are
//! walked the same way so the fallback net-name window starts at the same offset.
use super::cipher;
use crate::parsers::pytext::ascii_replace;
use memchr::memmem;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PinRecord {
    pub part_index: u32,
    pub pin_local_index: u32,
    pub x: i32,
    pub y: i32,
    pub pad_dx1: i32,
    pub pad_dy1: i32,
    pub pad_dx2: i32,
    pub pad_dy2: i32,
    pub has_pad_bbox: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ComponentPin {
    pub pad_index: u32,
    pub pin_index: u32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ComponentRecord {
    pub refdes: String,
    pub value: String,
    pub cx: i32,
    pub cy: i32,
    pub bbox_x1: i32,
    pub bbox_y1: i32,
    pub bbox_x2: i32,
    pub bbox_y2: i32,
    pub rotation: u32,
    pub kind: u32,
    pub pins: Vec<ComponentPin>,
}

#[derive(Debug, Clone, Default)]
pub struct TvwLayer {
    pub name: String,
    pub pins: Vec<PinRecord>,
}

#[derive(Debug, Default)]
pub struct TvwFile {
    pub layers: Vec<TvwLayer>,
    pub net_names: Vec<String>,
    pub components: Vec<ComponentRecord>,
}

// === Primitive readers (bounded by the buffer like struct.unpack_from) ===

fn struct_error(buf: &[u8], off: usize, size: usize) -> String {
    format!(
        "unpack_from requires a buffer of at least {} bytes for unpacking {size} bytes at offset {off} (actual buffer size is {})",
        off + size,
        buf.len()
    )
}

fn u32_at(buf: &[u8], off: usize) -> Option<u32> {
    buf.get(off..off.checked_add(4)?)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn i32_at(buf: &[u8], off: usize) -> Option<i32> {
    u32_at(buf, off).map(|v| v as i32)
}

fn read_u32(buf: &[u8], off: usize) -> Result<(u32, usize), String> {
    u32_at(buf, off)
        .map(|v| (v, off + 4))
        .ok_or_else(|| struct_error(buf, off, 4))
}

fn read_pascal(buf: &[u8], off: usize) -> Result<(&[u8], usize), String> {
    let n = usize::from(
        *buf.get(off)
            .ok_or_else(|| format!("pascal read past EOF at offset {off}"))?,
    );
    let end = off + 1 + n;
    if end > buf.len() {
        return Err(format!("pascal len {n} at {off} would overrun"));
    }
    Ok((&buf[off + 1..end], end))
}

pub fn is_production_binary(raw: &[u8]) -> bool {
    raw.len() >= 64
        && raw[0] == 0x13
        && &raw[1..20] == b"O95w-28ps49m 02v9o."
        && raw[20..24] == [1, 0, 0, 0]
}

fn read_file_header(buf: &[u8], mut off: usize) -> Result<usize, String> {
    let (_, next) = read_pascal(buf, off)?;
    off = read_u32(buf, next)?.1;
    for _ in 0..6 {
        let (text, next) = read_pascal(buf, off)?;
        let _ = cipher::decode(text);
        off = next;
    }
    off += 12;
    off = read_u32(buf, off)?.1; // layer count
    off = read_u32(buf, off)?.1;
    Ok(off)
}

struct LayerHeader {
    name: String,
    body_kind: u32,
    is_empty: bool,
}

fn read_layer_header(buf: &[u8], mut off: usize) -> Result<(LayerHeader, usize), String> {
    let (layer_type, next) = read_u32(buf, off)?;
    off = next;
    if layer_type == 4 {
        off = read_u32(buf, off)?.1;
    }
    off = read_u32(buf, off)?.1;
    off = read_u32(buf, off)?.1;
    let (name, next) = read_pascal(buf, off)?;
    let (_, next) = read_pascal(buf, next)?;
    let (path, next) = read_pascal(buf, next)?;
    let (body_kind, next) = read_u32(buf, next)?;
    let next = read_u32(buf, next)?.1;
    let next = read_u32(buf, next)?.1;
    let header = LayerHeader {
        name: ascii_replace(name),
        body_kind,
        is_empty: name.is_empty() && path.is_empty(),
    };
    Ok((header, next))
}

// === Custom polygon signature `05 00*7 [6..=15] "Custom"` ===

const POLY_PREFIX: &[u8] = b"\x05\x00\x00\x00\x00\x00\x00\x00";

/// Start offsets of every full signature match lying inside [start, end).
fn custom_poly_matches(buf: &[u8], start: usize, end: usize) -> Vec<usize> {
    let end = end.min(buf.len());
    if start >= end {
        return Vec::new();
    }
    memmem::find_iter(&buf[start..end], POLY_PREFIX)
        .map(|i| start + i)
        .filter(|&i| {
            i + 15 <= end && (6..=15).contains(&buf[i + 8]) && &buf[i + 9..i + 15] == b"Custom"
        })
        .collect()
}

fn last_polygon_pascal_end(buf: &[u8], start: usize, end: usize) -> Option<usize> {
    let sig = *custom_poly_matches(buf, start, end).last()?;
    let len_off = sig + 8;
    if len_off >= end {
        return None;
    }
    let pascal_end = len_off + 1 + usize::from(buf[len_off]);
    (pascal_end <= end).then_some(pascal_end)
}

// === Apertures ===

fn read_regular_dcode_at(buf: &[u8], off: usize, region_end: usize) -> Option<usize> {
    if off + 24 > region_end {
        return None;
    }
    let w = i32_at(buf, off + 4)?;
    let h = i32_at(buf, off + 8)?;
    let kind = u32_at(buf, off + 12)?;
    if !matches!(kind, 0 | 1 | 3) || w < 1 || h < 1 || w > 0x10_0000 || h > 0x10_0000 {
        return None;
    }
    Some(off + 24)
}

fn find_regular_dcode_run(buf: &[u8], start: usize, stop: usize) -> usize {
    let mut best = 0;
    for candidate in start..stop.saturating_sub(23).max(start) {
        let (mut cursor, mut run) = (candidate, 0);
        while cursor + 24 <= stop {
            match read_regular_dcode_at(buf, cursor, stop) {
                Some(next) => {
                    run += 1;
                    cursor = next;
                }
                None => break,
            }
        }
        best = best.max(run);
    }
    best
}

fn read_dcodes(buf: &[u8], mut off: usize, region_end: usize) -> (usize, usize) {
    if off + 4 > region_end {
        return (0, off);
    }
    let Some(count) = u32_at(buf, off) else {
        return (0, off);
    };
    off += 4;
    let count = count as usize;
    let mut apertures = 0;
    if count == 0 || count > 1_000_000 {
        return (0, off);
    }
    for _ in 0..count {
        if off + 20 > region_end {
            break;
        }
        let Some(kind) = u32_at(buf, off + 12) else {
            break;
        };
        if !matches!(kind, 0 | 1 | 3) {
            if kind != 5 {
                return (apertures, off);
            }
            let Some(last_poly_end) = last_polygon_pascal_end(buf, off, region_end) else {
                return (apertures, off);
            };
            let scan_limit = region_end.min(last_poly_end + 262_144);
            let pin_start = scan_best_pin_section(
                buf,
                (last_poly_end + 8).min(region_end),
                scan_limit,
                region_end,
                1,
            )
            .map(|b| b.offset);
            let custom_stop = match pin_start {
                Some(p) if p >= 8 => p - 8,
                _ => region_end,
            };
            let scan_stop = pin_start.unwrap_or(region_end);
            for sig in custom_poly_matches(buf, off + 12, scan_stop) {
                let Some(record) = sig.checked_sub(12) else {
                    continue;
                };
                if record < off || record >= custom_stop || record + 20 > region_end {
                    continue;
                }
                let (Some(w), Some(h)) = (i32_at(buf, record + 4), i32_at(buf, record + 8)) else {
                    continue;
                };
                if w < 1 || h < 1 || w > 0x10_0000 || h > 0x10_0000 {
                    continue;
                }
                apertures += 1;
                if apertures >= count {
                    break;
                }
            }
            if apertures < count {
                apertures = (apertures + find_regular_dcode_run(buf, last_poly_end, custom_stop))
                    .min(count);
            }
            return (apertures, custom_stop);
        }
        match read_regular_dcode_at(buf, off, region_end) {
            Some(next) => {
                apertures += 1;
                off = next;
            }
            None => return (apertures, off),
        }
    }
    (apertures, off)
}

// === Pins ===

fn read_pin_record(buf: &[u8], mut off: usize, region_end: usize) -> Option<(PinRecord, usize)> {
    if off + 18 > region_end {
        return None;
    }
    let mut rec = PinRecord {
        part_index: u32_at(buf, off)?,
        pin_local_index: u32_at(buf, off + 4)?,
        x: i32_at(buf, off + 8)?,
        y: i32_at(buf, off + 12)?,
        ..PinRecord::default()
    };
    let has_ext = buf[off + 17];
    off += 18;
    if has_ext != 0 {
        if off + 3 > region_end {
            return None;
        }
        let sub_a = buf[off];
        off += 1;
        if sub_a == 1 {
            if off + 12 > region_end {
                return None;
            }
            off += 12;
        }
        let sub_b = *buf.get(off)?;
        off += 1;
        if sub_b != 0 {
            if off + 16 > region_end {
                return None;
            }
            rec.pad_dx1 = i32_at(buf, off)?;
            rec.pad_dy1 = i32_at(buf, off + 4)?;
            rec.pad_dx2 = i32_at(buf, off + 8)?;
            rec.pad_dy2 = i32_at(buf, off + 12)?;
            rec.has_pad_bbox = true;
            off += 16;
        }
        let sub_c = *buf.get(off)?;
        off += 1;
        if sub_c != 0 {
            if off + 16 > region_end {
                return None;
            }
            off += 16;
        }
    }
    if off + 1 > region_end {
        return None;
    }
    Some((rec, off + 1))
}

fn is_plausible_pin(rec: &PinRecord) -> bool {
    i64::from(rec.x).abs() <= 5_000_000
        && i64::from(rec.y).abs() <= 5_000_000
        && rec.part_index < 1 << 31
        && rec.pin_local_index <= 0x10_0000
}

struct PinSection {
    offset: usize,
    pins: Vec<PinRecord>,
    end: usize,
    declared: usize,
}

fn try_walk_pins_at(
    buf: &[u8],
    off: usize,
    region_end: usize,
) -> Option<(Vec<PinRecord>, usize, usize)> {
    const MAX_PINS: u32 = 200_000;
    if off + 12 > region_end {
        return None;
    }
    let first = u32_at(buf, off)?;
    let count = u32_at(buf, off + 4)?;
    if count == 0 {
        return Some((Vec::new(), off + 8, 0));
    }
    if count > MAX_PINS || first > MAX_PINS {
        return None;
    }
    u32_at(buf, off + 8)?;
    let mut cursor = off + 12;
    let mut pins = Vec::new();
    for _ in 0..count {
        match read_pin_record(buf, cursor, region_end) {
            Some((rec, next)) if is_plausible_pin(&rec) => {
                pins.push(rec);
                cursor = next;
            }
            _ => break,
        }
    }
    if pins.is_empty() {
        return None;
    }
    if count >= 10 && (pins.len() as f64) < f64::max(2.0, f64::from(count) * 0.5) {
        return None;
    }
    Some((pins, cursor, count as usize))
}

fn looks_like_pin_section_header(buf: &[u8], off: usize, region_end: usize) -> bool {
    if off + 30 > region_end
        || buf[off + 3] != 0
        || buf[off + 7] != 0
        || buf[off + 11] != 0
        || buf[off + 15] != 0
    {
        return false;
    }
    let (Some(first), Some(count)) = (u32_at(buf, off), u32_at(buf, off + 4)) else {
        return false;
    };
    if !(1..=100_000).contains(&count) || first > 100_000 {
        return false;
    }
    match (i32_at(buf, off + 20), i32_at(buf, off + 24)) {
        (Some(x), Some(y)) => i64::from(x).abs() <= 5_000_000 && i64::from(y).abs() <= 5_000_000,
        _ => false,
    }
}

fn scan_best_pin_section(
    buf: &[u8],
    start: usize,
    end: usize,
    region_end: usize,
    step: usize,
) -> Option<PinSection> {
    let mut best: Option<PinSection> = None;
    let mut candidate = start;
    while candidate < end {
        if looks_like_pin_section_header(buf, candidate, region_end)
            && let Some((pins, after, declared)) = try_walk_pins_at(buf, candidate, region_end)
            && pins.len() > best.as_ref().map_or(0, |b| b.pins.len())
        {
            best = Some(PinSection {
                offset: candidate,
                pins,
                end: after,
                declared,
            });
        }
        candidate += step;
    }
    best
}

fn read_pins(buf: &[u8], off: usize, region_end: usize) -> (Vec<PinRecord>, usize, usize) {
    if let Some((pins, end, declared)) = try_walk_pins_at(buf, off, region_end)
        && !pins.is_empty()
    {
        return (pins, end, declared);
    }
    let start = last_polygon_pascal_end(buf, off, region_end).map_or(off, |p| p.max(off));
    match scan_best_pin_section(buf, start, region_end.saturating_sub(30), region_end, 4) {
        Some(best) => (best.pins, best.end, best.declared),
        None => (Vec::new(), off, 0),
    }
}

/// On the outer copper layers a second pad-like list can follow the primary
/// one. Component references index the primary list, not a later list whose
/// entries happen to have the same layout. Find its complete, framed record
/// sequence near the start of this layer, before attempting generic recovery.
fn primary_pad_section(buf: &[u8], body: usize, end: usize) -> Option<PinSection> {
    const PREAMBLE: [u8; 12] = [1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0];
    let region = buf.get(body..end)?;
    let apertures = u32_at(region, 0)?;
    if !(1..=1_000_000).contains(&apertures) {
        return None;
    }
    let search = &region[..region.len().min(262_144)];
    for i in memmem::find_iter(search, &PREAMBLE) {
        let header = body + i + 8;
        if header + 12 > end {
            break;
        }
        let count = u32_at(buf, header + 4)? as usize;
        if !(1..=200_000).contains(&count)
            || u32_at(buf, header + 8) != Some(2)
            || end.saturating_sub(header + 12) < count * 19
        {
            continue;
        }
        if let Some((pins, after, declared)) = try_walk_pins_at(buf, header, end)
            && pins.len() == declared
        {
            return Some(PinSection {
                offset: header,
                pins,
                end: after,
                declared,
            });
        }
    }
    None
}

// === Sections after the pin block (cursor only) ===

fn read_lines(buf: &[u8], mut off: usize, region_end: usize) -> usize {
    if off + 4 > region_end {
        return off;
    }
    let Some(count) = u32_at(buf, off) else {
        return off;
    };
    off += 4;
    if count == 0 || count > 10_000_000 || off + 4 > region_end {
        return off;
    }
    off += 4;
    for _ in 0..count {
        if off + 24 > region_end {
            break;
        }
        off += 24;
    }
    off
}

fn read_arcs(buf: &[u8], mut off: usize, region_end: usize) -> usize {
    if off + 4 > region_end {
        return off;
    }
    let Some(count) = i32_at(buf, off) else {
        return off;
    };
    off += 4;
    if count <= 0 || count > 10_000_000 || off + 4 > region_end {
        return off;
    }
    off += 4;
    for _ in 0..count {
        if off + 28 > region_end {
            break;
        }
        off += 28;
    }
    off
}

fn read_surfaces(buf: &[u8], mut off: usize, region_end: usize) -> usize {
    if off + 4 > region_end {
        return off;
    }
    let Some(count) = u32_at(buf, off) else {
        return off;
    };
    off += 4;
    if count == 0 || count > 1_000_000 || off + 4 > region_end {
        return off;
    }
    off += 4;
    for _ in 0..count {
        if off + 8 > region_end {
            break;
        }
        let Some(vc) = i32_at(buf, off + 4) else {
            break;
        };
        off += 8;
        if !(0..=50_000).contains(&vc) {
            return off;
        }
        let vc = vc as usize;
        if off + 8 * vc > region_end {
            break;
        }
        off += 8 * vc;
        if vc > 0 {
            if off + 4 > region_end {
                break;
            }
            off += 4;
        }
        if off + 4 > region_end {
            break;
        }
        let Some(voids) = u32_at(buf, off) else { break };
        off += 4;
        if voids > 100_000 {
            return off;
        }
        if voids > 0 {
            if off + 4 > region_end {
                return off;
            }
            off += 4;
        }
        for _ in 0..voids {
            if off + 4 > region_end {
                return off;
            }
            let Some(vv) = u32_at(buf, off) else {
                return off;
            };
            off += 4;
            if vv > 50_000 || off + 8 * vv as usize > region_end {
                return off;
            }
            off += 8 * vv as usize;
            if vv > 0 {
                if off + 4 > region_end {
                    return off;
                }
                off += 4;
            }
        }
    }
    off
}

fn read_texts(buf: &[u8], mut off: usize, region_end: usize) -> usize {
    if off + 4 > region_end {
        return off;
    }
    let Some(count) = u32_at(buf, off) else {
        return off;
    };
    off += 4;
    if count == 0 || count > 1_000_000 || off + 4 > region_end {
        return off;
    }
    off += 4;
    for _ in 0..count {
        if off + 1 > region_end {
            break;
        }
        let Ok((name, next)) = read_pascal(buf, off) else {
            break;
        };
        off = next;
        if off + 39 > region_end {
            break;
        }
        off += 39;
        if name.len() > 30 || name.iter().any(|&b| b != 0 && !(32..=126).contains(&b)) {
            return off;
        }
    }
    off
}

fn read_probes(buf: &[u8], mut off: usize, region_end: usize) -> usize {
    if off + 4 > region_end {
        return off;
    }
    let Some(magic) = u32_at(buf, off) else {
        return off;
    };
    off += 4;
    if magic != 7 || off + 4 > region_end {
        return off;
    }
    let Some(inner) = u32_at(buf, off) else {
        return off;
    };
    off += 4;
    if inner > 1_000_000 {
        return off;
    }
    let skip = 42 * inner as usize;
    if off + skip > region_end {
        return off;
    }
    off += skip;
    if off + 4 > region_end {
        return off;
    }
    let Some(named) = i32_at(buf, off) else {
        return off;
    };
    off += 4;
    if !(0..=1_000_000).contains(&named) {
        return off;
    }
    for _ in 0..named {
        if off + 20 > region_end {
            return off;
        }
        let has_name = buf[off + 19];
        off += 20;
        if has_name == 1 {
            match read_pascal(buf, off) {
                Ok((name, next)) => {
                    off = next;
                    if !name.iter().all(|b| (32..=126).contains(b)) {
                        return off;
                    }
                }
                Err(_) => return off,
            }
        } else {
            if off + 10 > region_end {
                return off;
            }
            off += 10;
        }
    }
    off
}

fn skip_nail_tail(buf: &[u8], mut off: usize, region_end: usize) -> usize {
    if off + 3 > region_end {
        return off;
    }
    let (marker_a, marker_b) = (buf[off], buf[off + 2]);
    off += 3;
    if marker_b == 1 {
        if off + 12 <= region_end {
            off += 12;
        }
    } else if marker_a == 1 && off + 20 <= region_end {
        off += 20;
    }
    off
}

fn read_nails(buf: &[u8], mut off: usize, region_end: usize) -> usize {
    if off + 4 > region_end {
        return off;
    }
    let Some(magic) = u32_at(buf, off) else {
        return off;
    };
    off += 4;
    if magic != 4 || off + 4 > region_end {
        return off;
    }
    let Some(first) = u32_at(buf, off) else {
        return off;
    };
    off += 4;
    if first > 1_000_000 {
        return off;
    }
    if first > 0 {
        if off + 4 > region_end {
            return off;
        }
        off += 4;
        for _ in 0..first {
            if off + 47 > region_end {
                return off;
            }
            off = skip_nail_tail(buf, off + 47, region_end);
            if off + 4 > region_end {
                return off;
            }
            off += 4;
        }
    }
    if off + 4 > region_end {
        return off;
    }
    let Some(second) = i32_at(buf, off) else {
        return off;
    };
    off += 4;
    if !(1..=1_000_000).contains(&second) || off + 4 > region_end {
        return off;
    }
    off += 4;
    for _ in 0..second {
        if off + 47 > region_end {
            return off;
        }
        off = skip_nail_tail(buf, off + 47, region_end);
        if off + 4 > region_end {
            return off;
        }
        off += 4;
    }
    off
}

fn read_postnails(buf: &[u8], mut off: usize, region_end: usize) -> usize {
    if off + 4 > region_end {
        return off;
    }
    let Some(count) = u32_at(buf, off) else {
        return off;
    };
    off += 4;
    if count == 0 || count > 1_000_000 || off + 4 > region_end {
        return off;
    }
    off += 4;
    let skip = count as usize * 9;
    if off + skip > region_end {
        off
    } else {
        off + skip
    }
}

fn read_layer_end(buf: &[u8], mut off: usize, region_end: usize) -> usize {
    while off < region_end && buf[off] == 0 {
        off += 1;
    }
    off
}

// === Layer markers ===

const MARKERS: [&[u8]; 19] = [
    b"TOP", b"BOTTOM", b"top", b"bottom", b"L1", b"L2", b"L3", b"L4", b"L5", b"L6", b"L7", b"L8",
    b"L9", b"L10", b"L11", b"L12", b"L13", b"L14", b"L15",
];

/// The earliest Pascal-prefixed layer name at or after `from`.
fn next_layer_marker(buf: &[u8], from: usize) -> Option<usize> {
    (from..buf.len()).find(|&i| {
        let n = usize::from(buf[i]);
        matches!(n, 2 | 3 | 6)
            && MARKERS
                .iter()
                .any(|m| m.len() == n && buf.get(i + 1..i + 1 + n) == Some(*m))
    })
}

// === Network names ===

fn read_counted_names(buf: &[u8], offset: usize, count: u32) -> Vec<String> {
    let mut cursor = offset + 8;
    let mut names = Vec::new();
    for _ in 0..count {
        if cursor >= buf.len() {
            break;
        }
        let n = usize::from(buf[cursor]);
        let end = (cursor + 1 + n).min(buf.len());
        names.push(crate::parsers::pytext::latin1(&buf[cursor + 1..end]));
        cursor += 1 + n;
    }
    names
}

fn try_read_network_names(buf: &[u8], after_layers: usize) -> Vec<String> {
    if let Some(gnd) = memmem::find(buf, b"\x03GND") {
        let search_start = gnd.saturating_sub(65_536);
        let mut offset = gnd;
        while offset > search_start {
            if let (Some(c1), Some(c2)) = (u32_at(buf, offset), u32_at(buf, offset + 4))
                && c1 == c2
                && (10..=50_000).contains(&c1)
            {
                let names = read_counted_names(buf, offset, c1);
                if names.iter().any(|n| n == "GND") {
                    return names;
                }
            }
            offset -= 1;
        }
    }
    let end = buf.len();
    let safe_window = end as i64 - (end / 4).max(4096) as i64;
    let window_start = (after_layers as i64).min(safe_window).max(0) as usize;
    if window_start + 8 >= end {
        return Vec::new();
    }
    let mut best: Vec<String> = Vec::new();
    let mut cursor = window_start;
    while cursor + 4 < end {
        let (names, stop) = scan_pascal_run(buf, cursor, end);
        if !names.is_empty() && names.len() >= best.len() {
            best = names;
            cursor = stop;
        } else {
            cursor += 1;
        }
    }
    best
}

fn scan_pascal_run(buf: &[u8], start: usize, end: usize) -> (Vec<String>, usize) {
    let mut names = Vec::new();
    let mut cursor = start;
    while cursor < end {
        let n = usize::from(buf[cursor]);
        if n == 0 || cursor + 1 + n > end {
            break;
        }
        let s = &buf[cursor + 1..cursor + 1 + n];
        if n > 64 || !s.iter().all(|b| (32..=126).contains(b)) {
            break;
        }
        names.push(String::from_utf8_lossy(s).into_owned());
        cursor += 1 + n;
    }
    (names, cursor)
}

// === Components ===

fn is_refdes(body: &[u8]) -> bool {
    let letters = body.iter().take_while(|b| b.is_ascii_uppercase()).count();
    let digits = body.len() - letters;
    (1..=5).contains(&letters)
        && (1..=5).contains(&digits)
        && body[letters..].iter().all(u8::is_ascii_digit)
}

/// A pin name, BOM reference or net label may also look like a placement when
/// followed by several plausible coordinates. In the framed placement layout,
/// a fixed-size prefix is followed by a tagged Pascal string for the value.
fn has_placement_frame(buf: &[u8], start: usize) -> bool {
    let Some(&name_len) = buf.get(start) else {
        return false;
    };
    let tag = start + 1 + usize::from(name_len) + 44;
    let Some(&len) = buf.get(tag + 1) else {
        return false;
    };
    buf[tag] == 1 && tag + 2 + usize::from(len) <= buf.len()
}

fn scan_component_records(buf: &[u8]) -> Vec<ComponentRecord> {
    let n = buf.len();
    let mut candidates = Vec::new();
    for i in 0..n.saturating_sub(1) {
        let plen = usize::from(buf[i]);
        if !(2..=8).contains(&plen) {
            continue;
        }
        let body = &buf[i + 1..(i + 1 + plen).min(n)];
        if body.len() != plen || !is_refdes(body) {
            continue;
        }
        if (plen == 2 || plen == 3) && body[0] == b'L' && body[1..].iter().all(u8::is_ascii_digit) {
            continue;
        }
        let at = i + 1 + plen;
        if at + 32 > n {
            continue;
        }
        let v: Vec<i64> = (0..6)
            .map(|k| i64::from(i32_at(buf, at + 4 * k).unwrap_or(0)))
            .collect();
        let (bx1, by1, bx2, by2, cx, cy) = (v[0], v[1], v[2], v[3], v[4], v[5]);
        if v.iter().any(|x| x.abs() > 10_000_000) || bx1 >= bx2 || by1 >= by2 {
            continue;
        }
        let (w, h) = (bx2 - bx1, by2 - by1);
        if w < 100 || h < 100 || w > 5_000_000 || h > 5_000_000 {
            continue;
        }
        let (mx, my) = (w / 2, h / 2);
        if !(bx1 - mx <= cx && cx <= bx2 + mx && by1 - my <= cy && cy <= by2 + my) {
            continue;
        }
        candidates.push(i);
    }
    // Reject lookalikes before splitting records: a false boundary can also
    // truncate the real component's pin list. Leave older unframed inputs on
    // the existing recovery path when this layout is not established.
    // Count distinct designators, not occurrences: a BOM can repeat a part
    // many times without supplying even one additional placement.
    let mut names = std::collections::HashSet::new();
    let mut framed_names = std::collections::HashSet::new();
    for &i in &candidates {
        let name = &buf[i + 1..i + 1 + usize::from(buf[i])];
        names.insert(name);
        if has_placement_frame(buf, i) {
            framed_names.insert(name);
        }
    }
    if !names.is_empty() && framed_names.len() * 3 >= names.len() * 2 {
        candidates.retain(|&i| has_placement_frame(buf, i));
    }
    let mut components = Vec::new();
    for (index, &start) in candidates.iter().enumerate() {
        let next = candidates.get(index + 1).copied().unwrap_or(n);
        if let Some(record) = parse_component_at(buf, start, next) {
            components.push(record);
        }
    }
    components
}

fn parse_component_at(buf: &[u8], start: usize, region_end: usize) -> Option<ComponentRecord> {
    let plen = usize::from(*buf.get(start)?);
    if !(1..=12).contains(&plen) {
        return None;
    }
    let mut o = start + 1;
    let refdes_bytes = buf.get(o..(o + plen).min(buf.len()))?;
    if !refdes_bytes.iter().all(|b| (32..=126).contains(b)) {
        return None;
    }
    let refdes = ascii_replace(refdes_bytes);
    o += plen;
    if o + 32 > region_end {
        return None;
    }
    let mut record = ComponentRecord {
        bbox_x1: i32_at(buf, o)?,
        bbox_y1: i32_at(buf, o + 4)?,
        bbox_x2: i32_at(buf, o + 8)?,
        bbox_y2: i32_at(buf, o + 12)?,
        cx: i32_at(buf, o + 16)?,
        cy: i32_at(buf, o + 20)?,
        rotation: u32_at(buf, o + 24)?,
        kind: u32_at(buf, o + 28)?,
        refdes,
        value: String::new(),
        pins: Vec::new(),
    };
    o += 32;
    if o + 12 > region_end {
        return None;
    }
    o += 12;

    let mut strings_ok = true;
    if o + 2 <= region_end {
        let (sep, len) = (buf[o], usize::from(buf[o + 1]));
        if sep == 1 && len <= 64 && o + 2 + len <= region_end {
            record.value = ascii_replace(&buf[o + 2..o + 2 + len]);
            o += 2 + len;
        } else {
            strings_ok = false;
        }
    }
    for _ in 0..3 {
        if strings_ok && o < region_end {
            let len = usize::from(buf[o]);
            if len <= 64 && o + 1 + len <= region_end {
                o += 1 + len;
            } else {
                strings_ok = false;
            }
        }
    }
    if o + 9 <= region_end {
        o += 5;
        let count = u32_at(buf, o)?;
        o += 4;
        let pin_count = if count <= 10_000 { count } else { 0 };
        if o + 8 <= region_end {
            o += 8;
        }
        for _ in 0..pin_count {
            if o + 12 > region_end {
                break;
            }
            let pad_index = u32_at(buf, o)?;
            let pin_index = u32_at(buf, o + 8)?;
            o += 12;
            if o + 1 > region_end {
                break;
            }
            let len = usize::from(buf[o]);
            o += 1;
            if len > 16 || o + len + 4 > region_end {
                break;
            }
            let name = &buf[o..o + len];
            if !name.iter().all(|b| (32..=126).contains(b)) {
                break;
            }
            record.pins.push(ComponentPin {
                pad_index,
                pin_index,
                name: ascii_replace(name),
            });
            o += len + 4;
        }
    }
    let first = record.refdes.chars().next()?;
    if first.is_ascii_digit() {
        return None;
    }
    Some(record)
}

// === Top level ===

pub fn parse(raw: &[u8]) -> Result<TvwFile, String> {
    if !is_production_binary(raw) {
        return Err("not a TVW production-binary file (magic mismatch)".into());
    }
    let mut off = read_file_header(raw, 0)?;
    let mut file = TvwFile::default();
    let mut last_off = off;
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    while let Some(marker) = next_layer_marker(raw, off) {
        if marker < 12 || marker - 12 < off {
            off = marker + 1;
            continue;
        }
        let header_start = marker - 12;
        let Ok((header, body_start)) = read_layer_header(raw, header_start) else {
            off = marker + 1;
            continue;
        };
        if header.is_empty {
            off = body_start;
            continue;
        }
        if !seen.insert(header.name.clone()) {
            break;
        }
        let next_marker = next_layer_marker(raw, body_start);
        let body_end = next_marker.map_or(raw.len(), |m| m.saturating_sub(12));
        let mut layer = TvwLayer {
            name: if header.name.is_empty() {
                "UNK".into()
            } else {
                header.name.clone()
            },
            pins: Vec::new(),
        };
        if header.body_kind == 0xb {
            file.layers.push(layer);
            off = next_marker.map_or(raw.len(), |m| m.saturating_sub(12));
            last_off = off;
            continue;
        }
        let primary = matches!(layer.name.to_ascii_uppercase().as_str(), "TOP" | "BOTTOM")
            .then(|| primary_pad_section(raw, body_start, body_end))
            .flatten();
        let (apertures, after_dcodes) = match &primary {
            Some(section) => (1, section.offset - 8),
            None => read_dcodes(raw, body_start, body_end),
        };
        let (a, b, after_b) = match (i32_at(raw, after_dcodes), i32_at(raw, after_dcodes + 4)) {
            (Some(a), Some(b)) if after_dcodes + 8 <= body_end => (a, b, after_dcodes + 8),
            _ => (0, 0, after_dcodes),
        };
        if apertures > 0 || a > 0 || b > 0 {
            let (pins, after_pins, declared) = match primary {
                Some(section) => (section.pins, section.end, section.declared),
                None => read_pins(raw, after_b, body_end),
            };
            let complete = declared > 0 && pins.len() == declared;
            layer.pins = pins;
            if complete {
                let mut cursor = read_lines(raw, after_pins, body_end);
                cursor = read_arcs(raw, cursor, body_end);
                cursor = read_surfaces(raw, cursor, body_end);
                cursor = read_texts(raw, cursor, body_end);
                if b != 2 && cursor + 4 <= body_end {
                    cursor += 4;
                }
                cursor = read_probes(raw, cursor, body_end);
                cursor = read_nails(raw, cursor, body_end);
                cursor = read_postnails(raw, cursor, body_end);
                cursor = read_lines(raw, cursor, body_end);
                last_off = read_layer_end(raw, cursor, body_end);
            } else {
                last_off = after_pins;
            }
        } else {
            last_off = after_b;
        }
        file.layers.push(layer);
        match next_marker {
            Some(m) => off = m.saturating_sub(12),
            None => break,
        }
    }
    file.net_names = try_read_network_names(raw, last_off);
    file.components = scan_component_records(raw);
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn framed_pads(xs: &[i32]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for word in [1u32, 0, 1, xs.len() as u32, 2] {
            bytes.extend(word.to_le_bytes());
        }
        for x in xs {
            bytes.extend(8u32.to_le_bytes());
            bytes.extend(1u32.to_le_bytes());
            bytes.extend(x.to_le_bytes());
            bytes.extend(500i32.to_le_bytes());
            bytes.extend([0u8; 3]);
        }
        bytes
    }

    #[test]
    fn uses_first_complete_outer_layer_table_not_larger_secondary_table() {
        let mut layer = 3u32.to_le_bytes().to_vec();
        layer.extend([0x55; 12]);
        layer.extend(framed_pads(&[400, 520]));
        layer.extend([0xff; 19]);
        layer.extend(framed_pads(&[10000, 9000, 8000]));
        let section = primary_pad_section(&layer, 0, layer.len()).unwrap();
        assert_eq!(section.declared, 2);
        assert_eq!((section.pins[0].x, section.pins[1].x), (400, 520));
    }

    #[test]
    fn primary_table_must_fit_entirely_in_current_layer() {
        let mut bytes = 2u32.to_le_bytes().to_vec();
        bytes.extend(framed_pads(&[120, 240]));
        for end in 0..bytes.len() {
            assert!(primary_pad_section(&bytes, 0, end).is_none());
        }
        assert!(primary_pad_section(&bytes, 0, bytes.len()).is_some());
        bytes[20..24].copy_from_slice(&9u32.to_le_bytes());
        assert!(primary_pad_section(&bytes, 0, bytes.len()).is_none());
    }

    #[test]
    fn pin_names_with_plausible_coordinates_are_not_component_records() {
        fn placement(name: &[u8], tag: u8) -> Vec<u8> {
            let mut v = vec![name.len() as u8];
            v.extend(name);
            for word in [100i32, 200, 400, 500, 250, 350, 0, 1] {
                v.extend(word.to_le_bytes());
            }
            v.extend([0; 12]);
            v.extend([tag, 0]);
            v.extend([0; 32]);
            v
        }
        let mut data = placement(b"U1", 1);
        for _ in 0..8 {
            data.extend(placement(b"A12", 255));
        }
        data.extend(placement(b"C7", 1));
        let names: Vec<_> = scan_component_records(&data)
            .into_iter()
            .map(|r| r.refdes)
            .collect();
        assert_eq!(names, ["U1", "C7"]);
        assert_eq!(
            scan_component_records(&placement(b"A12", 1))[0].refdes,
            "A12"
        );
    }

    #[test]
    fn refdes_pattern_and_pin_walk() {
        assert!(
            is_refdes(b"MPCIE1") && is_refdes(b"U7") && !is_refdes(b"7U") && !is_refdes(b"ABCDEF1")
        );
        let mut section = Vec::new();
        for v in [2u32, 2, 0] {
            section.extend(v.to_le_bytes());
        }
        for (part, x) in [(8u32, 1000i32), (16, -2000)] {
            section.extend(part.to_le_bytes());
            section.extend(1u32.to_le_bytes());
            section.extend(x.to_le_bytes());
            section.extend(500i32.to_le_bytes());
            section.extend([0u8, 0, 0]);
        }
        let (pins, end, declared) = try_walk_pins_at(&section, 0, section.len()).unwrap();
        assert_eq!((pins.len(), end, declared), (2, section.len(), 2));
        assert_eq!(pins[1].x, -2000);
    }

    #[test]
    fn rejects_non_tvw_data() {
        assert_eq!(
            parse(&[0u8; 80]).unwrap_err(),
            "not a TVW production-binary file (magic mismatch)"
        );
    }
}
