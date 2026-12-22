//! A loaded board plus the lookup tables the Python canvas and panels build on load.
use crate::models::{Board, Layer, PinId};
use crate::parsers::BoardLoader;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

pub const GRID_SIZE: f64 = 100.0;

#[derive(Debug, Default)]
pub struct PinGrid {
    cells: HashMap<(i64, i64), Vec<PinId>>,
}

impl PinGrid {
    pub fn cell(value: f64) -> i64 {
        (value / GRID_SIZE).floor() as i64
    }

    pub fn get(&self, gx: i64, gy: i64) -> &[PinId] {
        self.cells.get(&(gx, gy)).map_or(&[], Vec::as_slice)
    }
}

#[derive(Debug)]
pub struct Document {
    pub board: Board,
    /// Part and net names sorted like Python `sorted()` (code point order).
    pub part_names: Vec<String>,
    pub net_names: Vec<String>,
    pub top_grid: PinGrid,
    pub bottom_grid: PinGrid,
    /// Test points and TP/TEST/PAD/VIA/FID/MOUNT parts, excluded from connection wiring.
    pub tp_names: HashSet<String>,
}

impl Document {
    pub fn open(path: &Path) -> Result<Self, String> {
        Ok(Self::prepare(BoardLoader::load_board(path)?))
    }

    pub fn prepare(board: Board) -> Self {
        let mut part_names: Vec<String> = board.parts.keys().cloned().collect();
        let mut net_names: Vec<String> = board.nets.keys().cloned().collect();
        part_names.sort();
        net_names.sort();
        let mut top_grid = PinGrid::default();
        let mut bottom_grid = PinGrid::default();
        for (id, pin) in board.pins.iter().enumerate() {
            if !pin.x.is_finite() || !pin.y.is_finite() {
                continue;
            }
            let grid = match pin.layer {
                Layer::Bottom => &mut bottom_grid,
                _ => &mut top_grid,
            };
            grid.cells
                .entry((PinGrid::cell(pin.x), PinGrid::cell(pin.y)))
                .or_default()
                .push(id);
        }
        let mut tp_names: HashSet<String> =
            board.test_points.iter().map(|tp| tp.name.clone()).collect();
        for name in board.parts.keys() {
            let upper = name.to_uppercase();
            if ["TP", "TEST", "PAD", "VIA", "FIDUCIAL", "FID", "MOUNT"]
                .iter()
                .any(|p| upper.starts_with(p))
            {
                tp_names.insert(name.clone());
            }
        }
        Self {
            board,
            part_names,
            net_names,
            top_grid,
            bottom_grid,
            tp_names,
        }
    }

    pub fn grid(&self, layer: Layer) -> &PinGrid {
        if layer == Layer::Bottom {
            &self.bottom_grid
        } else {
            &self.top_grid
        }
    }
}

/// One background load at a time, like the Python QThread worker.
pub struct Loader {
    pending: Option<(PathBuf, Receiver<Result<Document, String>>)>,
}

impl Loader {
    pub fn new() -> Self {
        Self { pending: None }
    }

    pub fn is_loading(&self) -> bool {
        self.pending.is_some()
    }

    /// Returns false (and ignores the request) while another load is running.
    pub fn request(&mut self, path: PathBuf, wake: impl Fn() + Send + 'static) -> bool {
        if self.pending.is_some() {
            return false;
        }
        let (sender, receiver) = mpsc::channel();
        let target = path.clone();
        let spawned = thread::Builder::new()
            .name("board-loader".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(|| Document::open(&target))
                    .unwrap_or_else(|_| Err("The board parser stopped unexpectedly.".into()));
                let _ = sender.send(result);
                wake();
            });
        match spawned {
            Ok(_) => {
                self.pending = Some((path, receiver));
                true
            }
            Err(_) => false,
        }
    }

    pub fn poll(&mut self) -> Option<(PathBuf, Result<Document, String>)> {
        let (_, receiver) = self.pending.as_ref()?;
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("The board parser stopped unexpectedly.".into()),
        };
        let (path, _) = self.pending.take()?;
        Some((path, result))
    }
}

impl Default for Loader {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn sample_document_and_background_loader() {
        let doc = Document::open(Path::new("samples/test_sample.bdv")).unwrap();
        assert_eq!(doc.part_names, ["C1", "R1", "U1"]);
        assert_eq!(doc.board.nets["VCC"].pins, [0, 4, 7]);
        assert!(doc.tp_names.contains("TP_1"));
        assert_eq!(
            doc.grid(Layer::Bottom)
                .get(PinGrid::cell(50_000.0), PinGrid::cell(60_000.0)),
            [6]
        );

        let mut loader = Loader::new();
        assert!(loader.request("samples/test_sample.bdv".into(), || {}));
        assert!(!loader.request("samples/test_sample.bdv".into(), || {}));
        let start = std::time::Instant::now();
        loop {
            if let Some((_, result)) = loader.poll() {
                assert_eq!(result.unwrap().board.pins.len(), 8);
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!loader.is_loading());
    }
}
