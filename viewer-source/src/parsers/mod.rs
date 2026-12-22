//! Format detection in the same order as the Python `BoardLoader`.
pub mod asc;
pub mod bdv;
pub mod brd;
pub mod bvr;
pub mod cad;
pub mod cst;
pub mod fz;
pub mod pytext;
pub mod tvw;

use crate::models::Board;
use pytext::{extension, file_name, text_head};
use std::io::Read;
use std::path::Path;

pub const OPEN_FILTER: &[&str] = &[
    "tvw", "fz", "f2b", "brd", "cad", "bdv", "asc", "bvr", "bvr3", "cst",
];

/// The file dialog filters of the Python edition, in order.
pub const FILE_FILTERS: &[(&str, &[&str])] = &[
    ("All Supported Formats", OPEN_FILTER),
    ("TeboView", &["tvw"]),
    ("BoardView", &["bdv"]),
    ("TopTest / TestVue", &["brd"]),
    ("Fabmaster", &["fz", "f2b"]),
    ("GenCAD / Samsung CAD", &["cad"]),
    ("PADS / ASCII", &["asc"]),
    ("BoardView R", &["bvr", "bvr3"]),
    ("Compal CST", &["cst"]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Tvw,
    Fz,
    Bdv,
    Brd,
    Cad,
    Asc,
    Bvr,
    Cst,
}

fn byte_head(path: &Path, count: u64) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(count)
        .read_to_end(&mut head)
        .ok()?;
    Some(head)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    memchr::memmem::find(haystack, needle).is_some()
}

/// The first parser whose `can_parse` accepts the file, like the Python loader.
pub fn detect(path: &Path) -> Option<Format> {
    let ext = extension(path);
    let text_has = |count: usize, needles: &[&str]| {
        text_head(path, count).is_some_and(|h| needles.iter().any(|n| h.contains(n)))
    };
    if ext == ".tvw" {
        return Some(Format::Tvw);
    }
    if ext == ".fz" || ext == ".f2b" {
        return Some(Format::Fz);
    }
    if ext == ".bdv"
        || byte_head(path, 512).is_some_and(|h| {
            contains(&h, b"<<format.asc>>")
                || contains(&h, b"<<pins.asc>>")
                || contains(&h, b"dd:1.3?")
        })
    {
        return Some(Format::Bdv);
    }
    if ext == ".brd"
        || byte_head(path, 256).is_some_and(|h| {
            h.starts_with(&brd::ENCODED_HEADER)
                || [
                    &b"str_length:"[..],
                    b"Format:",
                    b"format:",
                    b"BRDOUT:",
                    b"NETS:",
                ]
                .iter()
                .any(|n| contains(&h, n))
        })
    {
        return Some(Format::Brd);
    }
    if ext == ".cad"
        || text_has(
            1024,
            &["COMP ", "C_PIN ", "$HEADER", "$COMPONENTS", "$SIGNALS"],
        )
    {
        return Some(Format::Cad);
    }
    if ext == ".asc" || text_has(512, &["!PADS", "*PART*", "*NET*", "Part ", "<<pins.asc>>"]) {
        return Some(Format::Asc);
    }
    if ext == ".bvr" || ext == ".bvr3" || text_has(512, &["<<Layout>>", "<<Pin>>"]) {
        return Some(Format::Bvr);
    }
    if ext == ".cst" {
        return Some(Format::Cst);
    }
    None
}

pub struct BoardLoader;

impl BoardLoader {
    pub fn load_board(path: impl AsRef<Path>) -> Result<Board, String> {
        let path = path.as_ref();
        if !path.is_file() {
            return Err(format!("File not found: {}", path.display()));
        }
        let name = file_name(path);
        match detect(path) {
            Some(Format::Tvw) => tvw::parse(path, name),
            Some(Format::Fz) => fz::parse(path, name),
            Some(Format::Bdv) => bdv::parse(path, name),
            Some(Format::Brd) => brd::parse(path, name),
            Some(Format::Cad) => cad::parse(path, name),
            Some(Format::Asc) => asc::parse(path, name),
            Some(Format::Bvr) => bvr::parse(path, name),
            Some(Format::Cst) => cst::parse(path, name),
            None => Err(format!("Unsupported file format: {}", extension(path))),
        }
    }
}
