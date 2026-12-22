//! Schematic PDFs through PdfCraft (`pdfcraft-render`): background opening and
//! a per-viewer render queue on PdfCraft's worker pool. No UI types here.
pub use pdfcraft_render::PageText;
use pdfcraft_render::{
    OpenError, RenderConfig, RenderPool, RenderRequest, RenderedPage, RequestKind, Tile,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// The Python reader's 100% zoom renders at 140 DPI.
pub const BASE_DPI: f32 = 140.0;

pub struct SchematicDocument {
    pub path: PathBuf,
    pub name: String,
    pub bytes: Arc<Vec<u8>>,
    /// Page sizes in points, after /Rotate.
    pub pages: Vec<(f32, f32)>,
}

impl SchematicDocument {
    pub fn open(path: &Path) -> Result<Self, String> {
        let bytes = Arc::new(std::fs::read(path).map_err(|e| e.to_string())?);
        let info = pdfcraft_render::inspect(bytes.clone(), None).map_err(|e| match e {
            OpenError::NeedsPassword => "the document is protected by a password".to_owned(),
            other => other.to_string(),
        })?;
        if info.pages.is_empty() {
            return Err("the document has no pages".into());
        }
        Ok(Self {
            path: path.to_path_buf(),
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            bytes,
            pages: info.pages.iter().map(|p| (p.width, p.height)).collect(),
        })
    }

    pub fn page_pixels(&self, page: usize, scale: f32) -> (u32, u32) {
        let (w, h) = self.pages[page];
        let scale = pdfcraft_render::effective_scale(w, h, scale);
        (
            pdfcraft_render::device_pixels(w, scale),
            pdfcraft_render::device_pixels(h, scale),
        )
    }
}

/// Opens a PDF on a background thread.
pub struct Opening {
    pub path: PathBuf,
    receiver: Receiver<Result<SchematicDocument, String>>,
}

impl Opening {
    pub fn start(path: PathBuf, wake: impl Fn() + Send + 'static) -> Self {
        let (sender, receiver) = mpsc::channel();
        let target = path.clone();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(|| SchematicDocument::open(&target))
                .unwrap_or_else(|_| Err("the PDF reader stopped unexpectedly".into()));
            let _ = sender.send(result);
            wake();
        });
        Self { path, receiver }
    }

    pub fn poll(&self) -> Option<Result<SchematicDocument, String>> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err("the PDF reader stopped unexpectedly".into()))
            }
        }
    }
}

/// Device pixels per tile side.
pub const TILE: u32 = 512;
/// Longest side, in device pixels, of the low-detail page backdrop.
pub const BACKDROP_SIDE: f32 = 1600.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyKind {
    Tile,
    Backdrop,
    Text,
}

/// One render job: a tile of a page at a device scale, the page's backdrop, or its text layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub page: usize,
    pub scale_bits: u32,
    pub x: u32,
    pub y: u32,
    pub kind: KeyKind,
}

impl TileKey {
    pub fn tile(page: usize, scale: f32, x: u32, y: u32) -> Self {
        Self {
            page,
            scale_bits: scale.to_bits(),
            x,
            y,
            kind: KeyKind::Tile,
        }
    }

    pub fn backdrop(doc: &SchematicDocument, page: usize) -> Self {
        let (w, h) = doc.pages[page];
        let scale = (BACKDROP_SIDE / w.max(h)).clamp(0.1, 4.0);
        Self {
            page,
            scale_bits: scale.to_bits(),
            x: 0,
            y: 0,
            kind: KeyKind::Backdrop,
        }
    }

    pub fn text(page: usize) -> Self {
        Self {
            page,
            scale_bits: 0,
            x: 0,
            y: 0,
            kind: KeyKind::Text,
        }
    }

    pub fn scale(&self) -> f32 {
        f32::from_bits(self.scale_bits)
    }

    fn request(&self, doc: &SchematicDocument, tag: u64) -> RenderRequest {
        match self.kind {
            KeyKind::Text => RenderRequest {
                page: self.page,
                kind: RequestKind::Text,
                scale: 1.0,
                tag,
                ..Default::default()
            },
            KeyKind::Backdrop => RenderRequest {
                page: self.page,
                scale: self.scale(),
                tag,
                preview: true,
                ..Default::default()
            },
            KeyKind::Tile => {
                let (w, h) = page_device_pixels(doc, self.page, self.scale());
                let tile = Tile {
                    x: self.x,
                    y: self.y,
                    w: TILE.min(w - self.x),
                    h: TILE.min(h - self.y),
                };
                RenderRequest {
                    page: self.page,
                    scale: self.scale(),
                    tile: Some(tile),
                    tag,
                    ..Default::default()
                }
            }
        }
    }
}

/// Size in device pixels of a page rendered in tiles at `scale` (tiles are never scale-capped).
pub fn page_device_pixels(doc: &SchematicDocument, page: usize, scale: f32) -> (u32, u32) {
    let (w, h) = doc.pages[page];
    (
        pdfcraft_render::device_pixels(w, scale),
        pdfcraft_render::device_pixels(h, scale),
    )
}

/// Tiles of a `page_px` raster that intersect `view` (device pixels, page-relative),
/// grown by one tile on each side, nearest to the view centre first.
pub fn visible_tiles(page_px: (u32, u32), view: [f32; 4]) -> Vec<(u32, u32)> {
    let columns = page_px.0.div_ceil(TILE) as i64;
    let rows = page_px.1.div_ceil(TILE) as i64;
    let t = TILE as f32;
    let range = |lo: f32, hi: f32, count: i64| {
        ((lo / t).floor() as i64 - 1).max(0)..((hi / t).ceil() as i64 + 1).min(count)
    };
    let (cx, cy) = ((view[0] + view[2]) / 2.0, (view[1] + view[3]) / 2.0);
    let mut tiles: Vec<(u32, u32)> = Vec::new();
    if view[2] <= view[0] || view[3] <= view[1] {
        return tiles;
    }
    for row in range(view[1], view[3], rows) {
        for column in range(view[0], view[2], columns) {
            tiles.push((column as u32 * TILE, row as u32 * TILE));
        }
    }
    let distance = |&(x, y): &(u32, u32)| {
        let (dx, dy) = (x as f32 + t / 2.0 - cx, y as f32 + t / 2.0 - cy);
        dx * dx + dy * dy
    };
    tiles.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
    tiles
}

/// Keeps PdfCraft's queue equal to the rasters still missing; a key keeps its tag while
/// queued so an unchanged request is never cancelled and restarted.
pub struct TileRenderer {
    pool: RenderPool,
    next_tag: u64,
    queued: Vec<(TileKey, u64)>,
}

impl TileRenderer {
    pub fn new(doc: &SchematicDocument) -> Self {
        let threads = std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .saturating_sub(1)
            .clamp(1, 6);
        Self {
            pool: RenderPool::new(doc.bytes.clone(), threads, RenderConfig::default()),
            next_tag: 1,
            queued: Vec::new(),
        }
    }

    pub fn submit(&mut self, doc: &SchematicDocument, keys: &[TileKey]) {
        if self.queued.len() == keys.len() && self.queued.iter().zip(keys).all(|((a, _), b)| a == b)
        {
            return;
        }
        let mut queued = Vec::with_capacity(keys.len());
        for key in keys {
            let tag = match self.queued.iter().find(|(k, _)| k == key) {
                Some(&(_, tag)) => tag,
                None => {
                    self.next_tag += 1;
                    self.next_tag
                }
            };
            queued.push((*key, tag));
        }
        self.pool.set_queue(
            queued
                .iter()
                .map(|(key, tag)| key.request(doc, *tag))
                .collect(),
        );
        self.queued = queued;
    }

    pub fn is_pending(&self) -> bool {
        !self.queued.is_empty()
    }

    /// Finished rasters that are still wanted.
    pub fn poll(&mut self) -> Vec<(TileKey, RenderedPage)> {
        let mut done = Vec::new();
        while let Some(page) = self.pool.try_recv() {
            if let Some(index) = self
                .queued
                .iter()
                .position(|(_, tag)| *tag == page.request.tag)
            {
                done.push((self.queued.remove(index).0, page));
            }
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A one-page PDF with a filled rectangle, written by hand.
    pub fn tiny_pdf() -> Vec<u8> {
        let content = b"0 0 1 rg 10 10 80 40 re f 0 g BT /F1 12 Tf 100 70 Td (PR5701 +3VALW) Tj ET";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_owned(),
            format!(
                "<< /Length {} >>\nstream\n{}\nendstream",
                content.len(),
                std::str::from_utf8(content).unwrap()
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n{}\nendobj\n", i + 1, body).bytes());
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            pdf.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        pdf
    }

    fn wait(renderer: &mut TileRenderer) -> Vec<(TileKey, RenderedPage)> {
        let started = Instant::now();
        let mut done = Vec::new();
        while renderer.is_pending() {
            done.extend(renderer.poll());
            assert!(started.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
        done
    }

    #[test]
    fn tiles_cover_the_view_and_render_seamlessly() {
        assert_eq!(
            visible_tiles((2000, 1200), [600.0, 0.0, 900.0, 100.0]),
            [
                (512, 0),
                (0, 0),
                (1024, 0),
                (512, 512),
                (0, 512),
                (1024, 512)
            ]
        );
        assert!(visible_tiles((2000, 1200), [5.0, 5.0, 5.0, 9.0]).is_empty());

        let path =
            std::env::temp_dir().join(format!("boardviewer-schematic-{}.pdf", std::process::id()));
        std::fs::write(&path, tiny_pdf()).unwrap();
        let doc = SchematicDocument::open(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(doc.pages, [(200.0, 100.0)]);
        let scale = 7.0;
        assert_eq!(page_device_pixels(&doc, 0, scale), (1400, 700));
        let mut renderer = TileRenderer::new(&doc);
        let keys: Vec<TileKey> = visible_tiles((1400, 700), [0.0, 0.0, 1400.0, 700.0])
            .into_iter()
            .map(|(x, y)| TileKey::tile(0, scale, x, y))
            .collect();
        assert_eq!(keys.len(), 6);
        // A superseded set is dropped; only the latest keys come back.
        renderer.submit(&doc, &[TileKey::tile(0, 1.0, 0, 0)]);
        renderer.submit(&doc, &keys);
        let done = wait(&mut renderer);
        assert_eq!(done.len(), 6);
        let mut canvas = vec![0u8; 1400 * 700 * 4];
        for (key, page) in &done {
            assert!(page.error.is_none(), "{:?}", page.error);
            for row in 0..page.height {
                let src =
                    &page.rgba[(row * page.width * 4) as usize..][..(page.width * 4) as usize];
                let at = (((key.y + row) * 1400 + key.x) * 4) as usize;
                canvas[at..at + src.len()].copy_from_slice(src);
            }
        }
        // The rectangle spans 70..630 x 70..350 device px (y measured from the top).
        let px = |x: usize, y: usize| &canvas[(y * 1400 + x) * 4..][..4];
        assert_eq!(px(30, 30), [255, 255, 255, 255]);
        for (x, y) in [(511, 400), (512, 400), (100, 511), (100, 512), (600, 600)] {
            assert_eq!(px(x, y), [0, 0, 255, 255], "seam at {x},{y}");
        }
        assert_eq!(px(700, 600), [255, 255, 255, 255]);

        let backdrop = TileKey::backdrop(&doc, 0);
        renderer.submit(&doc, &[backdrop]);
        let done = wait(&mut renderer);
        assert_eq!(
            (done[0].1.width, done[0].1.height),
            (800, 400),
            "backdrop scale is capped at 4"
        );
        assert!(SchematicDocument::open(Path::new("samples/test_sample.bdv")).is_err());
    }
}
