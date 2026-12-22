//! The online library's catalog: one small `catalog.json` in the GitHub repo
//! listing every model, with its files stored as assets of a per-model release.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Catalog format version written by this build.
pub const SCHEMA: u32 = 1;
/// Path of the catalog inside the repository.
pub const CATALOG_PATH: &str = "catalog.json";
/// Largest file the Control Panel accepts (the library's models are 2–10 MB).
pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// Boardview extensions the viewer opens (see `parsers::FILE_FILTERS`).
pub const BOARD_EXTENSIONS: &[&str] = &[
    "tvw", "fz", "f2b", "brd", "cad", "bdv", "asc", "bvr", "bvr3", "cst",
];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub schema: u32,
    /// UTC time of the last change, `YYYY-MM-DDTHH:MM:SSZ`.
    #[serde(default)]
    pub updated: String,
    /// Newest first.
    #[serde(default)]
    pub models: Vec<Model>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Model {
    /// Stable identifier: a slug of the first title plus a short hash.
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub added: String,
    pub updated: String,
    /// The GitHub release holding this model's files, and its tag.
    pub release_id: u64,
    pub tag: String,
    #[serde(default)]
    pub board: Option<LibraryFile>,
    #[serde(default)]
    pub pdf: Option<LibraryFile>,
    /// Optional extension to schema 1. Old catalogs have not been checked yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_info: Option<super::match_info::MatchInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryFile {
    /// Asset name on GitHub and file name in the local cache.
    pub name: String,
    /// The file's name on the admin's computer when it was posted.
    pub original_name: String,
    pub size: u64,
    /// Lower-case hex SHA-256 of the file, checked after every download.
    pub sha256: String,
    /// Public download URL (`browser_download_url`).
    pub url: String,
    pub asset_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    Board,
    Pdf,
}

impl FileKind {
    pub fn label(self) -> &'static str {
        match self {
            FileKind::Board => "boardview",
            FileKind::Pdf => "schematic PDF",
        }
    }
}

impl Catalog {
    /// Parse `catalog.json`; an empty file is an empty catalog.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.trim().is_empty() {
            return Ok(Self::new());
        }
        let catalog: Catalog =
            serde_json::from_str(text).map_err(|e| format!("catalog.json is not valid: {e}"))?;
        if catalog.schema > SCHEMA {
            return Err(format!(
                "catalog.json uses format {} but this program understands up to {SCHEMA}; please update BoardViewer.",
                catalog.schema
            ));
        }
        Ok(catalog)
    }

    pub fn new() -> Self {
        Self {
            schema: SCHEMA,
            updated: String::new(),
            models: Vec::new(),
        }
    }

    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into());
        text.push('\n');
        text
    }

    pub fn find(&self, id: &str) -> Option<&Model> {
        self.models.iter().find(|m| m.id == id)
    }

    /// Models whose title or description contain every word of `query`.
    pub fn search<'a>(&'a self, query: &str) -> Vec<&'a Model> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        self.models
            .iter()
            .filter(|m| {
                let haystack = format!("{} {}", m.title, m.description).to_lowercase();
                words.iter().all(|w| haystack.contains(w.as_str()))
            })
            .collect()
    }
}

impl Model {
    pub fn file(&self, kind: FileKind) -> Option<&LibraryFile> {
        match kind {
            FileKind::Board => self.board.as_ref(),
            FileKind::Pdf => self.pdf.as_ref(),
        }
    }

    pub fn total_size(&self) -> u64 {
        self.board
            .iter()
            .chain(self.pdf.iter())
            .map(|f| f.size)
            .sum()
    }

    /// Badge text for the boardview, e.g. `CAD`, `TVW`.
    pub fn board_badge(&self) -> Option<String> {
        let board = self.board.as_ref()?;
        Some(
            Path::new(&board.name)
                .extension()
                .map(|e| e.to_string_lossy().to_uppercase())
                .unwrap_or_else(|| "BRD".into()),
        )
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `1.2 MB`, `850 KB`.
pub fn format_size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else {
        format!("{} KB", bytes.div_ceil(1024).max(1))
    }
}
