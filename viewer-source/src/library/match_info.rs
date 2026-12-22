//! Read-only compatibility report stored with a catalog entry.
use serde::{Deserialize, Serialize};
pub const GOOD_FROM: u8 = 85;
pub const WARN_BELOW: u8 = 60;

/// The result kept in the catalog with a model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchInfo {
    /// 0–100, or `None` when it cannot be measured (PDF without text).
    pub score: Option<u8>,
    /// [found, checked] for each measure.
    pub parts: [u32; 2],
    pub nets: [u32; 2],
    pub links: [u32; 2],
    /// A board number from the file names and whether the PDF mentions it.
    pub board_id: Option<String>,
    pub board_id_found: bool,
    /// UTC time of the check.
    pub checked: String,
    pub method: u8,
    pub pages: usize,
    pub text_pages: usize,
    pub missing_examples: Vec<String>,
}

impl MatchInfo {
    /// `Match 92%` / `Match N/A`.
    pub fn label(&self) -> String {
        match self.score {
            Some(score) => format!("Match {score}%"),
            None => "Match N/A".into(),
        }
    }

    /// One line per measure, for viewer tooltips.
    pub fn details(&self) -> Vec<String> {
        let share = |[found, total]: [u32; 2]| {
            if total == 0 {
                "not measurable".to_owned()
            } else {
                format!(
                    "{found} / {total}  ({:.0}%)",
                    f64::from(found) * 100.0 / f64::from(total)
                )
            }
        };
        let mut lines = vec![
            format!("Parts found in the schematic: {}", share(self.parts)),
            format!("Nets found in the schematic: {}", share(self.nets)),
            format!("Part/net pairs on the same PDF page: {}", share(self.links)),
        ];
        if let Some(id) = &self.board_id {
            lines.push(format!(
                "Board number {id}: {}",
                if self.board_id_found {
                    "found in the schematic"
                } else {
                    "not found in the schematic"
                }
            ));
        }
        lines.push(format!(
            "Readable text on {} / {} pages. Estimated compatibility, not pin-by-pin verification.",
            self.text_pages, self.pages
        ));
        if self.score.is_none() {
            lines.push(
                if self.text_pages == 0 {
                    "No extractable PDF text (possibly scanned)."
                } else {
                    "Insufficient board or schematic identifiers to compare."
                }
                .into(),
            );
        }
        if !self.missing_examples.is_empty() {
            lines.push(format!(
                "Missing parts (examples): {}",
                self.missing_examples.join(", ")
            ));
        }
        lines
    }
}
