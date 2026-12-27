//! Port of `app/ui/schematic_viewer.py` on PdfCraft, extended with text
//! search, text selection, a marker tool and wheel page navigation.
//! Pages render on PdfCraft's worker threads in tiles, never on the UI thread.
use super::theme::{self, CYAN, NEON, bold, hex, regular, semibold};
use boardviewer::schematic::{
    BASE_DPI, KeyKind, PageText, SchematicDocument, TileKey, TileRenderer, page_device_pixels,
    visible_tiles,
};
use eframe::egui::{
    self, Align2, Color32, Pos2, Rect, Sense, Stroke, StrokeKind, TextEdit, TextureHandle, Vec2,
    pos2, vec2,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum SchematicEvent {
    /// Close the schematic view.
    CloseRequested,
    /// "Find in Parts": look the selected text up as a part on the board.
    FindPart(String),
    /// "Find in Nets": look the selected text up as a net on the board.
    FindNet(String),
    /// "Find in Schematic" searched every page without a match.
    NotFound(String),
}

/// Turn selected PDF text into a part or net name: the first word, without
/// the punctuation that surrounds names in schematics ("(PQ605)," → "PQ605").
pub fn reference_from_selection(text: &str) -> Option<String> {
    let word = text.split_whitespace().next()?;
    let trimmed = word.trim_matches(|c: char| {
        matches!(
            c,
            ',' | ';' | ':' | '(' | ')' | '[' | ']' | '{' | '}' | '"' | '\'' | '<' | '>' | '='
        )
    });
    // Net names may end in '.', '?' or '!' only as punctuation.
    let trimmed = trimmed.trim_end_matches(['.', '?', '!']);
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Hand,
    Select,
    Marker,
}

/// Marker pens: colour and width in PDF points.
const PENS: [(&str, Color32, f32); 4] = [
    ("Red", Color32::from_rgb(230, 30, 30), 1.6),
    ("Blue", Color32::from_rgb(20, 90, 230), 1.6),
    ("Green", Color32::from_rgb(0, 160, 70), 1.6),
    (
        "Highlighter",
        Color32::from_rgba_premultiplied(102, 92, 0, 102),
        9.0,
    ),
];

/// One wheel notch in egui points.
const WHEEL_NOTCH: f32 = 50.0;
const PDF_ZOOM_MIN: f32 = 0.4;
const PDF_ZOOM_MAX: f32 = 6.0;
/// Zoom used by "Find in Schematic" to show the part close up (400 %).
const FIND_ZOOM: f32 = 4.0;
/// Space around the pages and between consecutive pages (screen points).
const PAGE_MARGIN: f32 = 15.0;
const PAGE_GAP: f32 = 14.0;
/// Smooth scrolling: time constant of the glide towards the target (seconds);
/// a wheel notch settles in about a quarter of a second.
const GLIDE_SECONDS: f32 = 0.07;

/// Upper bound for cached page rasters (tiles and backdrops), in bytes of RGBA.
pub const CACHE_LIMIT: usize = 192 * 1024 * 1024;

struct CachedTile {
    texture: TextureHandle,
    size: (u32, u32),
    last_used: u64,
}

/// Rendered tiles and backdrops, evicted least-recently-used beyond `CACHE_LIMIT`.
#[derive(Default)]
pub struct TileCache {
    tiles: HashMap<TileKey, CachedTile>,
    bytes: usize,
    frame: u64,
}

impl TileCache {
    fn insert(&mut self, key: TileKey, texture: TextureHandle, size: (u32, u32)) {
        self.bytes += size.0 as usize * size.1 as usize * 4;
        if let Some(old) = self.tiles.insert(
            key,
            CachedTile {
                texture,
                size,
                last_used: self.frame,
            },
        ) {
            self.bytes -= old.size.0 as usize * old.size.1 as usize * 4;
        }
    }

    fn touch(&mut self, key: &TileKey) -> Option<&CachedTile> {
        let frame = self.frame;
        self.tiles.get_mut(key).map(|tile| {
            tile.last_used = frame;
            &*tile
        })
    }

    /// Evict the oldest rasters not drawn this frame until under `limit`.
    fn trim(&mut self, limit: usize) {
        if self.bytes <= limit {
            return;
        }
        let mut order: Vec<(u64, TileKey)> = self
            .tiles
            .iter()
            .filter(|(_, t)| t.last_used < self.frame)
            .map(|(k, t)| (t.last_used, *k))
            .collect();
        order.sort_unstable_by_key(|(used, _)| *used);
        for (_, key) in order {
            if self.bytes <= limit {
                break;
            }
            if let Some(tile) = self.tiles.remove(&key) {
                self.bytes -= tile.size.0 as usize * tile.size.1 as usize * 4;
            }
        }
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.tiles.len()
    }
}

#[derive(Debug, Clone)]
struct Selection {
    page: usize,
    anchor: usize,
    glyphs: Vec<usize>,
}

#[derive(Debug, Clone)]
struct InkStroke {
    /// Points in PDF view space (points, y down).
    points: Vec<[f32; 2]>,
    pen: usize,
}

#[derive(Default)]
struct Search {
    query: String,
    /// Matches per page, as glyph ranges in reading order.
    matches: BTreeMap<usize, Vec<Range<usize>>>,
    /// The highlighted match: (page, index on that page).
    current: Option<(usize, usize)>,
    jump_pending: bool,
    /// Match whole words only (set by "Find in Schematic" so "C1" skips "C10").
    whole_words: bool,
    /// "Find in Schematic": zoom in on each match it shows.
    zoom_to_match: bool,
}

impl Search {
    fn total(&self) -> usize {
        self.matches.values().map(Vec::len).sum()
    }

    fn ordinal(&self) -> Option<usize> {
        let (page, index) = self.current?;
        Some(
            self.matches
                .range(..page)
                .map(|(_, m)| m.len())
                .sum::<usize>()
                + index
                + 1,
        )
    }

    fn step(&mut self, forward: bool) {
        let flat: Vec<(usize, usize)> = self
            .matches
            .iter()
            .flat_map(|(p, m)| (0..m.len()).map(move |i| (*p, i)))
            .collect();
        if flat.is_empty() {
            return;
        }
        let next = match self.current.and_then(|c| flat.iter().position(|&f| f == c)) {
            Some(i) if forward => (i + 1) % flat.len(),
            Some(i) => (i + flat.len() - 1) % flat.len(),
            None if forward => 0,
            None => flat.len() - 1,
        };
        self.current = Some(flat[next]);
    }
}

pub struct SchematicViewer {
    standalone: bool,
    doc: Option<SchematicDocument>,
    requested_pdf: Option<PathBuf>,
    renderer: Option<TileRenderer>,
    cache: TileCache,
    texts: HashMap<usize, Arc<PageText>>,
    text_failed: HashSet<usize>,
    /// Scroll offset of the page area last frame, and one to apply next frame.
    scroll_offset: Vec2,
    pending_scroll: Option<Vec2>,
    content_size: Vec2,
    /// Visible size of the scroll area last frame.
    viewport: Vec2,
    body: Rect,
    /// Screen rectangle of every page last frame (pages are laid out one under another).
    page_rects: Vec<Rect>,
    /// Smooth scrolling: where the view is gliding to.
    scroll_target: Option<Vec2>,
    /// The page number box has the keyboard (don't overwrite what is typed).
    page_edit_focused: bool,
    /// Screen x of the page navigation (◀) in the first header row; the search
    /// bar in the second row starts under it.
    search_x: f32,
    /// Zoom wheel travel not yet turned into a zoom step (touchpads).
    zoom_wheel: f32,
    /// The current mouse press was used to zoom (button held + wheel): its
    /// release is not a click and opens no menu.
    press_zoomed: bool,
    /// Options → Mouse: wheel distance, drag speed and Ctrl+wheel zoom multipliers.
    pub scroll_speed: f32,
    pub drag_speed: f32,
    pub zoom_speed: f32,
    pub smooth_scroll: bool,
    page: usize,
    zoom: f32,
    page_text: String,
    title: String,
    title_tip: String,
    tool: Tool,
    pen: usize,
    selection: Option<Selection>,
    strokes: HashMap<usize, Vec<InkStroke>>,
    drawing: Option<InkStroke>,
    /// Page of the stroke being drawn.
    drawing_page: usize,
    /// Pages of finished strokes, newest last (for Undo).
    stroke_pages: Vec<usize>,
    search: Search,
    focus_search: bool,
    events: Vec<SchematicEvent>,
}

impl Default for SchematicViewer {
    fn default() -> Self {
        Self {
            doc: None,
            standalone: false,
            requested_pdf: None,
            renderer: None,
            cache: TileCache::default(),
            texts: HashMap::new(),
            text_failed: HashSet::new(),
            scroll_offset: Vec2::ZERO,
            pending_scroll: None,
            content_size: Vec2::ZERO,
            viewport: Vec2::ZERO,
            body: Rect::NOTHING,
            page_rects: Vec::new(),
            scroll_target: None,
            page_edit_focused: false,
            search_x: 0.0,
            zoom_wheel: 0.0,
            press_zoomed: false,
            scroll_speed: 1.0,
            drag_speed: 1.0,
            zoom_speed: 1.0,
            smooth_scroll: true,
            page: 0,
            zoom: 1.0,
            page_text: "1".into(),
            title: "📄 Schematic PDF Reader".into(),
            title_tip: String::new(),
            tool: Tool::Hand,
            pen: 0,
            selection: None,
            strokes: HashMap::new(),
            drawing: None,
            drawing_page: 0,
            stroke_pages: Vec::new(),
            search: Search::default(),
            focus_search: false,
            events: Vec::new(),
        }
    }
}

impl SchematicViewer {
    pub fn from_document(doc: SchematicDocument, standalone: bool) -> Self {
        Self {
            standalone,
            title: format!("📄 {}", doc.name),
            title_tip: doc.path.display().to_string(),
            renderer: Some(TileRenderer::new(&doc)),
            doc: Some(doc),
            pending_scroll: Some(Vec2::ZERO),
            ..Self::default()
        }
    }

    pub fn path(&self) -> Option<&std::path::Path> {
        self.doc.as_ref().map(|doc| doc.path.as_path())
    }

    pub fn attach_to_board(&mut self) {
        self.standalone = false;
    }

    pub fn take_open_request(&mut self) -> Option<PathBuf> {
        self.requested_pdf.take()
    }

    pub fn has_document(&self) -> bool {
        self.doc.is_some()
    }

    /// Opening a PDF or waiting for a raster or text layer.
    pub fn busy(&self) -> bool {
        self.scroll_target.is_some() || self.renderer.as_ref().is_some_and(TileRenderer::is_pending)
    }

    pub fn page_count(&self) -> usize {
        self.doc.as_ref().map_or(0, |d| d.pages.len())
    }

    pub fn take_events(&mut self) -> Vec<SchematicEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn browse_pdf(&mut self, ctx: &egui::Context) -> bool {
        let picked = rfd::FileDialog::new()
            .set_title("Open Schematic Diagram (PDF)")
            .add_filter("PDF Files", &["pdf"])
            .add_filter("All Files", &["*"])
            .pick_file();
        match picked {
            Some(path) => {
                self.requested_pdf = Some(path);
                ctx.request_repaint();
                true
            }
            None => false,
        }
    }

    /// Poll rendering and text jobs even while the PDF is hidden.
    pub fn tick(&mut self, ctx: &egui::Context) {
        let finished = self
            .renderer
            .as_mut()
            .map(TileRenderer::poll)
            .unwrap_or_default();
        for (key, page) in finished {
            if key.kind == KeyKind::Text {
                match page.text {
                    Some(text) => {
                        self.add_search_matches(key.page, &text);
                        self.texts.insert(key.page, text);
                    }
                    None => {
                        self.text_failed.insert(key.page);
                    }
                }
                continue;
            }
            if let Some(error) = &page.error {
                self.title = format!("❌ Error: {error}");
                continue;
            }
            let image = egui::ColorImage::from_rgba_premultiplied(
                [page.width as usize, page.height as usize],
                &page.rgba,
            );
            let texture = ctx.load_texture(
                format!("schematic-{key:?}"),
                image,
                egui::TextureOptions::LINEAR,
            );
            self.cache.insert(key, texture, (page.width, page.height));
        }
        if self.search.jump_pending
            && self.search.current.is_none()
            && !self.search.matches.is_empty()
        {
            self.search.step(true);
        }
        if self.search.jump_pending
            && let Some((page, index)) = self.search.current
        {
            self.search.jump_pending = false;
            self.show_match(page, index);
        }
        // "Find in Schematic": report once every page was searched without a hit.
        if self.search.zoom_to_match
            && self.doc.is_some()
            && !self.search.query.trim().is_empty()
            && self.searched_pages() >= self.page_count()
            && self.search.total() == 0
        {
            self.search.zoom_to_match = false;
            self.events.push(SchematicEvent::NotFound(
                self.search.query.trim().to_owned(),
            ));
        }
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    // === Navigation and zoom ===

    /// Go to a page: the view glides to its top.
    fn set_page(&mut self, page: usize) {
        if page < self.page_count() {
            self.page = page;
            let (rects, _) = self.layout(self.zoom);
            if let Some(rect) = rects.get(page) {
                let x = self.scroll_target.unwrap_or(self.scroll_offset).x;
                self.glide_to(vec2(x, rect.min.y - PAGE_MARGIN));
            }
        }
        self.page_text = (self.page + 1).to_string();
    }

    pub fn next_page(&mut self) {
        if self.page + 1 < self.page_count() {
            self.set_page(self.page + 1);
        }
    }

    pub fn prev_page(&mut self) {
        if self.page > 0 {
            self.set_page(self.page - 1);
        }
    }

    pub fn zoom_in(&mut self) {
        self.set_zoom(self.zoom * 1.25, None);
    }

    pub fn zoom_out(&mut self) {
        self.set_zoom(self.zoom / 1.25, None);
    }

    /// Start fresh when the user comes back from the board: no search, selection or
    /// marker strokes, zoom 100 %. The page stays where it was.
    pub fn reset_session(&mut self) {
        self.selection = None;
        self.drawing = None;
        self.strokes.clear();
        self.stroke_pages.clear();
        self.tool = Tool::Hand;
        self.search.whole_words = false;
        self.focus_search = false;
        self.set_query(String::new());
        self.reset_zoom();
    }

    #[cfg(test)]
    pub fn session_is_clean(&self) -> bool {
        self.selection.is_none()
            && self.tool == Tool::Hand
            && self.drawing.is_none()
            && self.strokes.values().all(Vec::is_empty)
            && self.search.query.is_empty()
            && !self.search.whole_words
            && (self.zoom - 1.0).abs() < 1e-6
    }

    #[cfg(test)]
    pub fn dirty_session_for_test(&mut self) {
        self.zoom = 2.5;
        self.tool = Tool::Marker;
        self.search.whole_words = true;
        self.search.query = "PQ605".into();
        self.strokes.entry(self.page).or_default().push(InkStroke {
            points: vec![[1.0, 1.0], [2.0, 2.0]],
            pen: self.pen,
        });
    }

    pub fn reset_zoom(&mut self) {
        self.set_zoom(1.0, None);
    }

    /// Change zoom keeping the content under `anchor` (default: the view centre) in place.
    fn set_zoom(&mut self, zoom: f32, anchor: Option<Pos2>) {
        let zoom = zoom.clamp(PDF_ZOOM_MIN, PDF_ZOOM_MAX);
        let old_zoom = self.zoom;
        self.zoom = zoom;
        if !self.body.is_positive() || (zoom / old_zoom - 1.0).abs() < 1e-6 || self.doc.is_none() {
            return;
        }
        // The point of the page under the anchor stays under the anchor.
        let anchor = anchor.unwrap_or(self.body.center()) - self.body.min;
        let content = self.scroll_offset + anchor;
        let old = self.layout(old_zoom).0;
        let page = page_at_y(&old, content.y);
        let local = (content - old[page].min.to_vec2()) / (BASE_DPI / 72.0 * old_zoom);
        let new = self.layout(zoom).0;
        let point = new[page].min.to_vec2() + local * (BASE_DPI / 72.0 * zoom);
        self.scroll_to(point - anchor);
    }

    /// Fit Width for the page area as it was last shown (menu command).
    pub fn fit_width_to_view(&mut self) {
        let width = if self.body.is_positive() {
            self.body.width()
        } else {
            1000.0
        };
        self.fit_width(width);
    }

    /// Current page, 0-based.
    pub fn current_page(&self) -> usize {
        self.page
    }

    pub fn zoom_percent(&self) -> u32 {
        (self.zoom * 100.0).round() as u32
    }

    /// Ctrl+F: put the cursor in the search box.
    pub fn focus_search(&mut self) {
        self.focus_search = true;
    }

    pub fn fit_width(&mut self, viewport_width: f32) {
        let Some(doc) = &self.doc else { return };
        let page_width = doc.pages[self.page].0 * (BASE_DPI / 72.0);
        if page_width > 0.0 {
            self.set_zoom(((viewport_width - 40.0) / page_width).clamp(0.4, 3.0), None);
        }
    }

    fn points_per_pt(&self) -> f32 {
        BASE_DPI / 72.0 * self.zoom
    }

    /// Largest valid scroll offset for `page` at `zoom`. egui does not clamp an offset
    /// requested for the next frame, so an out-of-range one draws an empty (black) frame.
    /// Size of the visible page area (last frame, or a sensible default).
    fn view_size(&self) -> Vec2 {
        if self.viewport.x > 0.0 && self.viewport.y > 0.0 {
            self.viewport
        } else if self.body.is_positive() {
            self.body.size()
        } else {
            vec2(800.0, 500.0)
        }
    }

    /// Every page's rectangle in scroll-content coordinates (pages one under
    /// another, centred, with a small gap) and the content size, at `zoom`.
    fn layout(&self, zoom: f32) -> (Vec<Rect>, Vec2) {
        let Some(doc) = self.doc.as_ref() else {
            return (Vec::new(), Vec2::ZERO);
        };
        let view = self.view_size();
        let scale = BASE_DPI / 72.0 * zoom;
        let widest = doc.pages.iter().map(|p| p.0).fold(0.0, f32::max) * scale;
        let width = (widest + 2.0 * PAGE_MARGIN).max(view.x);
        let mut y = PAGE_MARGIN;
        let rects = doc
            .pages
            .iter()
            .map(|&(w, h)| {
                let size = vec2(w, h) * scale;
                let x = ((width - size.x) / 2.0).max(PAGE_MARGIN);
                let rect = Rect::from_min_size(pos2(x, y), size);
                y += size.y + PAGE_GAP;
                rect
            })
            .collect();
        let height = (y - PAGE_GAP + PAGE_MARGIN).max(view.y);
        (rects, vec2(width, height))
    }

    /// Largest scroll offset at `zoom`.
    fn max_scroll(&self, zoom: f32) -> Vec2 {
        (self.layout(zoom).1 - self.view_size()).max(Vec2::ZERO)
    }

    fn clamp_scroll(&self, offset: Vec2) -> Vec2 {
        let max = self.max_scroll(self.zoom);
        vec2(offset.x.clamp(0.0, max.x), offset.y.clamp(0.0, max.y))
    }

    /// Jump straight to `offset` (dragging, zooming).
    fn scroll_to(&mut self, offset: Vec2) {
        self.scroll_target = None;
        self.pending_scroll = Some(self.clamp_scroll(offset));
    }

    /// Glide smoothly to `offset` (wheel, page buttons, search).
    fn glide_to(&mut self, offset: Vec2) {
        self.scroll_target = Some(self.clamp_scroll(offset));
    }

    /// Plain wheel: one continuous scroll through all the pages, smoothed.
    fn wheel(&mut self, delta: Vec2) {
        let delta = delta * self.scroll_speed;
        let base = self.scroll_target.unwrap_or(self.scroll_offset);
        if self.smooth_scroll {
            self.glide_to(base - delta);
        } else {
            self.scroll_to(base - delta);
        }
    }

    // === Text: selection and search ===

    /// Escape: clear the selection, then the search. Returns false when there was nothing to clear.
    pub fn escape(&mut self) -> bool {
        if self.drawing.take().is_some() || self.selection.take().is_some() {
            return true;
        }
        if !self.search.query.is_empty() {
            self.set_query(String::new());
            return true;
        }
        false
    }

    pub fn selected_text(&self) -> Option<String> {
        let selection = self.selection.as_ref()?;
        let text = self.texts.get(&selection.page)?;
        let value = text.column_text(&selection.glyphs);
        (!value.trim().is_empty()).then_some(value)
    }

    fn select_word_at(&mut self, page: usize, at: [f32; 2]) {
        let Some(text) = self.texts.get(&page) else {
            return;
        };
        if let Some((first, last)) = text
            .glyph_at(at[0], at[1])
            .or_else(|| text.nearest(at[0], at[1]))
            .and_then(|i| text.word_at(i))
        {
            self.selection = Some(Selection {
                page,
                anchor: first,
                glyphs: (first..=last).collect(),
            });
        }
    }

    fn extend_selection(&mut self, at: [f32; 2]) {
        let Some(selection) = self.selection.as_mut() else {
            return;
        };
        let Some(text) = self.texts.get(&selection.page) else {
            return;
        };
        let Some(head) = text.nearest(at[0], at[1]) else {
            return;
        };
        let anchor = selection.anchor;
        selection.glyphs = text
            .visual_between(anchor, head, Some(at[0]))
            .unwrap_or_else(|| (anchor.min(head)..=anchor.max(head)).collect());
    }

    pub fn set_query(&mut self, query: String) {
        // A search typed by the user keeps the zoom; only "Find in Schematic" zooms in.
        self.search.zoom_to_match = false;
        self.search.query = query;
        self.search.matches.clear();
        self.search.current = None;
        self.search.jump_pending = !self.search.query.trim().is_empty();
        let texts: Vec<(usize, Arc<PageText>)> =
            self.texts.iter().map(|(p, t)| (*p, t.clone())).collect();
        for (page, text) in texts {
            self.add_search_matches(page, &text);
        }
    }

    fn add_search_matches(&mut self, page: usize, text: &PageText) {
        let query = self.search.query.trim();
        if query.is_empty() {
            return;
        }
        let found = text.find_opts(query, false, self.search.whole_words);
        if !found.is_empty() {
            self.search.matches.insert(page, found);
        }
    }

    /// "Find in Schematic": search for a part/net name as a whole word and jump
    /// to the first match as soon as it is found.
    pub fn find_reference(&mut self, name: &str) {
        self.selection = None;
        self.search.whole_words = true;
        self.set_query(name.trim().to_owned());
        self.search.zoom_to_match = true;
    }

    pub fn live_search_state(&self) -> serde_json::Value {
        serde_json::json!({
            "query": self.search.query,
            "matches_so_far": self.search.total(),
            "highlighted_page": self.search.current.map(|(page, _)| page + 1),
            "visible_page": self.doc.as_ref().map(|_| self.current_page() + 1),
            "finished": self.doc.is_some() && self.searched_pages() >= self.page_count(),
            "unreadable_pages": self.text_failed.len(),
            "zoom_percent": self.zoom_percent()
        })
    }

    #[cfg(test)]
    pub fn search_query(&self) -> &str {
        &self.search.query
    }

    #[cfg(test)]
    pub fn search_whole_words(&self) -> bool {
        self.search.whole_words
    }

    #[cfg(test)]
    pub fn push_event_for_test(&mut self, event: SchematicEvent) {
        self.events.push(event);
    }

    pub fn search_step(&mut self, forward: bool) {
        self.search.step(forward);
        if let Some((page, index)) = self.search.current {
            self.show_match(page, index);
        } else {
            self.search.jump_pending = true;
        }
    }

    /// Turn to the match's page and scroll it to the centre of the view.
    fn show_match(&mut self, page: usize, index: usize) {
        self.set_page(page);
        let (Some(text), Some(range)) = (
            self.texts.get(&page),
            self.search.matches.get(&page).and_then(|m| m.get(index)),
        ) else {
            return;
        };
        let Some(rect) = text.line_rects(range.clone()).first().copied() else {
            return;
        };
        // "Find in Schematic": close up on the part (the layout changes, so jump).
        let zoom_in = self.search.zoom_to_match && (self.zoom - FIND_ZOOM).abs() > 1e-3;
        if zoom_in {
            self.zoom = FIND_ZOOM;
        }
        let (rects, _) = self.layout(self.zoom);
        let Some(page_rect) = rects.get(page) else {
            return;
        };
        let scale = self.points_per_pt();
        let centre = page_rect.min.to_vec2()
            + vec2((rect[0] + rect[2]) / 2.0, (rect[1] + rect[3]) / 2.0) * scale;
        let offset = centre - self.view_size() / 2.0;
        if zoom_in {
            self.scroll_to(offset);
            // The page number follows once the jump has been applied.
            self.page = page;
        } else {
            self.glide_to(offset);
        }
    }

    fn searched_pages(&self) -> usize {
        self.texts.len() + self.text_failed.len()
    }

    // === Marker ===

    pub fn undo_stroke(&mut self) -> bool {
        let page = self.stroke_pages.pop().unwrap_or(self.page);
        self.strokes.get_mut(&page).and_then(Vec::pop).is_some()
    }

    fn clear_strokes(&mut self) {
        let page = self.page;
        self.strokes.remove(&page);
        self.stroke_pages.retain(|&p| p != page);
    }

    // === UI ===

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), 74.0));
        let body = Rect::from_min_max(egui::pos2(rect.min.x, header.max.y), rect.max);
        ui.painter().rect_filled(header, 0.0, hex(0x12161a));
        ui.painter().line_segment(
            [header.left_bottom(), header.right_bottom()],
            Stroke::new(1.0, hex(0x1f272e)),
        );
        let row1 = Rect::from_min_size(header.min, vec2(header.width(), 40.0));
        let row2 = Rect::from_min_max(pos2(header.min.x, row1.max.y), header.max);
        ui.painter().line_segment(
            [
                row1.left_bottom() + vec2(10.0, 0.0),
                row1.right_bottom() - vec2(10.0, 0.0),
            ],
            Stroke::new(1.0, hex(0x1b2228)),
        );
        let mut fit = false;
        self.header_row(ui, row1, &mut fit);
        self.tools_row(ui, row2);
        if fit {
            self.fit_width(body.width());
        }
        self.keyboard(ui);
        self.page_area(ui, body);
    }

    fn header_row(&mut self, ui: &mut egui::Ui, row: Rect, fit: &mut bool) {
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(row.shrink2(vec2(10.0, 2.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.set_clip_rect(row);
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&self.title)
                            .font(bold(12.0))
                            .color(NEON),
                    )
                    .truncate(),
                )
                .on_hover_text(&self.title_tip);
                if theme::outline_button(ui, "Open PDF...").clicked() {
                    let ctx = ui.ctx().clone();
                    self.browse_pdf(&ctx);
                }
                ui.add_space(14.0);
                self.search_x = ui.cursor().min.x;
                if small_button(ui, "◀", 28.0)
                    .on_hover_text("Previous Page (Wheel up / PageUp)")
                    .clicked()
                {
                    self.prev_page();
                }
                let edit = ui.add(
                    TextEdit::singleline(&mut self.page_text)
                        .desired_width(30.0)
                        .horizontal_align(egui::Align::Center)
                        .background_color(hex(0x0d1114)),
                );
                self.page_edit_focused = edit.has_focus();
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    match self.page_text.trim().parse::<usize>() {
                        Ok(n) if n >= 1 && n <= self.page_count() => self.set_page(n - 1),
                        _ => self.page_text = (self.page + 1).to_string(),
                    }
                }
                ui.label(
                    egui::RichText::new(format!("/ {}", self.page_count().max(1)))
                        .font(regular(11.0))
                        .color(hex(0x8899a6)),
                );
                if small_button(ui, "▶", 28.0)
                    .on_hover_text("Next Page (Wheel down / PageDown)")
                    .clicked()
                {
                    self.next_page();
                }
                ui.add_space(14.0);
                if small_button(ui, "-", 26.0)
                    .on_hover_text("Zoom Out (Ctrl+Minus / Ctrl+Wheel)")
                    .clicked()
                {
                    self.zoom_out();
                }
                let (label, _) = ui.allocate_exact_size(vec2(42.0, 20.0), Sense::hover());
                ui.painter().text(
                    label.center(),
                    Align2::CENTER_CENTER,
                    format!("{}%", (self.zoom * 100.0).round() as i32),
                    semibold(11.0),
                    CYAN,
                );
                if small_button(ui, "+", 26.0)
                    .on_hover_text("Zoom In (Ctrl+Plus / Ctrl+Wheel)")
                    .clicked()
                {
                    self.zoom_in();
                }
                if small_button(ui, "Fit Width", 64.0)
                    .on_hover_text("Fit page to window width")
                    .clicked()
                {
                    *fit = true;
                }
                if small_button(ui, "100%", 44.0)
                    .on_hover_text("Reset to original scale 100%")
                    .clicked()
                {
                    self.reset_zoom();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if small_button(ui, "✕", 26.0)
                        .on_hover_text("Close Schematic View")
                        .clicked()
                    {
                        self.events.push(SchematicEvent::CloseRequested);
                    }
                });
            },
        );
    }

    fn tools_row(&mut self, ui: &mut egui::Ui, row: Rect) {
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(row.shrink2(vec2(10.0, 3.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.set_clip_rect(row);
                ui.spacing_mut().item_spacing.x = 4.0;
                for (tool, label, width, tip) in [
                    (
                        Tool::Hand,
                        "✋ Move",
                        72.0,
                        "Move tool: drag to move the page (H)",
                    ),
                    (
                        Tool::Select,
                        "𝐈 Select Text",
                        104.0,
                        "Text tool: drag to select text, Ctrl+C to copy (T)",
                    ),
                    (
                        Tool::Marker,
                        "✏ Marker",
                        82.0,
                        "Marker: draw on the page (M). Ctrl+Z undoes the last line.",
                    ),
                ] {
                    if theme::text_button(ui, label, vec2(width, 26.0), self.tool == tool, true)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        self.tool = tool;
                    }
                }
                if self.tool == Tool::Marker {
                    ui.add_space(6.0);
                    for (index, (name, color, _)) in PENS.iter().enumerate() {
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                        let swatch = if index == 3 {
                            Color32::from_rgb(255, 230, 0)
                        } else {
                            *color
                        };
                        ui.painter().circle_filled(rect.center(), 8.0, swatch);
                        let ring = if self.pen == index {
                            NEON
                        } else if response.hovered() {
                            theme::TEAL
                        } else {
                            hex(0x333d47)
                        };
                        ui.painter().circle_stroke(
                            rect.center(),
                            10.0,
                            Stroke::new(if self.pen == index { 2.0 } else { 1.0 }, ring),
                        );
                        if response.on_hover_text(*name).clicked() {
                            self.pen = index;
                        }
                    }
                    ui.add_space(4.0);
                    if small_button(ui, "↶ Undo", 64.0)
                        .on_hover_text("Undo the last line on this page (Ctrl+Z)")
                        .clicked()
                    {
                        self.undo_stroke();
                    }
                    if small_button(ui, "Clear Page", 78.0)
                        .on_hover_text("Remove all marker lines on this page")
                        .clicked()
                    {
                        self.clear_strokes();
                    }
                } else if let Some(text) = self.selected_text() {
                    ui.add_space(6.0);
                    if small_button(ui, "Copy", 52.0)
                        .on_hover_text("Copy the selected text (Ctrl+C)")
                        .clicked()
                    {
                        ui.ctx().copy_text(text);
                    }
                }
                // Search bar: under the page navigation of the first row.
                let gap = (self.search_x - ui.cursor().min.x).max(14.0);
                ui.add_space(gap);
                let mut query = self.search.query.clone();
                let edit = ui.add(
                    TextEdit::singleline(&mut query)
                        .hint_text("🔍 Search in PDF...  (Ctrl+F)")
                        .desired_width(240.0)
                        .background_color(hex(0x0d1114)),
                );
                if self.focus_search {
                    edit.request_focus();
                    self.focus_search = false;
                }
                if edit.changed() {
                    self.set_query(query);
                }
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let backwards = ui.input(|i| i.modifiers.shift);
                    self.search_step(!backwards);
                    edit.request_focus();
                }
                if theme::text_button(ui, "ab", vec2(30.0, 26.0), self.search.whole_words, true)
                    .on_hover_text("Whole words only (C1 does not match C10)")
                    .clicked()
                {
                    self.search.whole_words = !self.search.whole_words;
                    let query = self.search.query.clone();
                    self.set_query(query);
                }
                if small_button(ui, "▲", 26.0)
                    .on_hover_text("Previous match (Shift+Enter)")
                    .clicked()
                {
                    self.search_step(false);
                }
                if small_button(ui, "▼", 26.0)
                    .on_hover_text("Next match (Enter)")
                    .clicked()
                {
                    self.search_step(true);
                }
                let total = self.search.total();
                let pages = self.page_count();
                let status = if self.search.query.trim().is_empty() {
                    String::new()
                } else if self.searched_pages() < pages {
                    format!("Searching {}/{}", self.searched_pages(), pages)
                } else if total == 0 {
                    "No matches".into()
                } else {
                    format!(
                        "{} / {}",
                        self.search.ordinal().map_or("-".into(), |n| n.to_string()),
                        total
                    )
                };
                let color = if total == 0 && self.searched_pages() >= pages && !status.is_empty() {
                    hex(0xf43f5e)
                } else {
                    CYAN
                };
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(status)
                        .font(semibold(11.0))
                        .color(color),
                );
            },
        );
    }

    fn keyboard(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            self.focus_search = true;
        }
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::C))
            && let Some(text) = self.selected_text()
        {
            ctx.copy_text(text);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)) {
            self.undo_stroke();
        }
        let (up, down) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
            )
        });
        if up || down {
            self.wheel(vec2(0.0, if up { WHEEL_NOTCH } else { -WHEEL_NOTCH }));
        }
        let (page_up, page_down, hand, text, marker) = ctx.input(|i| {
            let plain = !i.modifiers.command && !i.modifiers.alt;
            (
                i.key_pressed(egui::Key::PageUp),
                i.key_pressed(egui::Key::PageDown),
                plain && i.key_pressed(egui::Key::H),
                plain && i.key_pressed(egui::Key::T),
                plain && i.key_pressed(egui::Key::M),
            )
        });
        if page_up {
            self.prev_page();
        }
        if page_down {
            self.next_page();
        }
        for (pressed, tool) in [
            (hand, Tool::Hand),
            (text, Tool::Select),
            (marker, Tool::Marker),
        ] {
            if pressed {
                self.tool = tool;
            }
        }
    }

    fn page_area(&mut self, ui: &mut egui::Ui, body: Rect) {
        self.body = body;
        self.cache.frame += 1;
        ui.painter().rect_filled(body, 0.0, theme::WINDOW);
        if self.doc.is_none() {
            let message = "No PDF page loaded";
            ui.painter().text(
                body.center(),
                Align2::CENTER_CENTER,
                message,
                regular(12.0),
                Color32::from_rgb(90, 110, 130),
            );
            return;
        }
        // Python shows 140 DPI x zoom at 100%; tiles render at the screen's physical pixels.
        let ppp = ui.ctx().pixels_per_point();
        let points_per_pt = self.points_per_pt();
        let device_scale = points_per_pt * ppp;
        let hovered_body = ui.rect_contains_pointer(body);
        // A press that zoomed (button held + wheel) ends without a click or menu.
        let buttons_idle = ui.input(|i| {
            !i.pointer.any_down() && !i.pointer.any_released() && !i.pointer.any_click()
        });
        if buttons_idle {
            self.press_zoomed = false;
        }
        let (ctrl_wheel, wheel) = ui.input(|i| {
            let mut zoom = Vec::new();
            let mut scroll = Vec2::ZERO;
            if !hovered_body {
                return (zoom, scroll);
            }
            // Ctrl + wheel, or wheel while the left or right button is held, zooms.
            let held = i.pointer.primary_down() || i.pointer.secondary_down();
            for event in &i.events {
                if let egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } = event
                {
                    let factor = match unit {
                        egui::MouseWheelUnit::Point => 1.0,
                        egui::MouseWheelUnit::Line => WHEEL_NOTCH,
                        egui::MouseWheelUnit::Page => body.height(),
                    };
                    if modifiers.command || held {
                        if delta.y != 0.0 {
                            let at = i.pointer.hover_pos().unwrap_or(body.center());
                            zoom.push((delta.y * factor, at, held && !modifiers.command));
                        }
                    } else if modifiers.shift {
                        scroll.x += (if delta.x != 0.0 { delta.x } else { delta.y }) * factor;
                    } else {
                        scroll += *delta * factor;
                    }
                }
            }
            (zoom, scroll)
        });

        // Smooth scrolling: an instant jump wins, else glide part of the way.
        let mut apply = self.pending_scroll.take();
        if apply.is_none()
            && let Some(target) = self.scroll_target
        {
            let dt = ui.input(|i| i.stable_dt);
            let (next, arrived) = glide_step(self.scroll_offset, target, dt);
            if arrived {
                self.scroll_target = None;
            } else {
                ui.ctx().request_repaint();
            }
            apply = Some(next);
        }
        let source = egui::containers::scroll_area::ScrollSource {
            scroll_bar: true,
            ..egui::containers::scroll_area::ScrollSource::NONE
        };
        let mut scroll = egui::ScrollArea::both()
            .id_salt("schematic-scroll")
            .auto_shrink([false, false])
            .scroll_source(source);
        if let Some(offset) = apply {
            scroll = scroll.scroll_offset(offset);
        }
        let (layout, content) = self.layout(self.zoom);
        // Rasters wanted now (visible), and ahead of the scroll (just outside the view).
        let mut wanted: Vec<TileKey> = Vec::new();
        let mut ahead: Vec<TileKey> = Vec::new();
        let mut screen_rects = Vec::new();
        let mut visible_pages = Vec::new();
        let mut interaction = None;
        let output = ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            scroll.show(ui, |ui| {
                let (area, response) = ui.allocate_exact_size(content, Sense::click_and_drag());
                // Snap to physical pixels so 1:1 tiles stay sharp and seamless.
                let snap = |p: Pos2| pos2((p.x * ppp).round() / ppp, (p.y * ppp).round() / ppp);
                screen_rects = layout
                    .iter()
                    .map(|r| Rect::from_min_size(snap(area.min + r.min.to_vec2()), r.size()))
                    .collect();
                let clip = ui.clip_rect();
                let reach = clip.expand2(vec2(0.0, clip.height()));
                let first = page_at_y(&screen_rects, reach.min.y);
                for (page, &page_rect) in screen_rects.iter().enumerate().skip(first) {
                    if page_rect.min.y > reach.max.y {
                        break;
                    }
                    if page_rect.intersects(clip) {
                        visible_pages.push(page);
                        self.draw_page(
                            ui.painter(),
                            page,
                            page_rect,
                            clip,
                            ppp,
                            device_scale,
                            &mut wanted,
                        );
                    } else if page_rect.intersects(reach) {
                        self.prefetch_page(page, page_rect, reach, ppp, device_scale, &mut ahead);
                    }
                }
                interaction = Some(response);
            })
        });
        self.page_rects = screen_rects;
        self.scroll_offset = output.inner.state.offset;
        self.content_size = output.inner.content_size;
        let viewport = output.inner.inner_rect.size();
        self.viewport = viewport;
        // The page number follows the scroll (not while gliding to a chosen page).
        if self.scroll_target.is_none() && !layout.is_empty() {
            let page = page_at_y(&layout, self.scroll_offset.y + viewport.y * 0.5);
            if page != self.page {
                self.page = page;
                if !self.page_edit_focused {
                    self.page_text = (page + 1).to_string();
                }
            }
        }
        if let Some(response) = interaction {
            self.interact(ui, &response);
        }
        let Some(doc) = self.doc.as_ref() else { return };
        for &page in &visible_pages {
            if !self.texts.contains_key(&page) && !self.text_failed.contains(&page) {
                wanted.push(TileKey::text(page));
            }
        }
        // Low-resolution previews of the pages just before and after the view.
        if let (Some(&first), Some(&last)) = (visible_pages.first(), visible_pages.last()) {
            for page in [first.checked_sub(1), Some(last + 1), Some(last + 2)]
                .into_iter()
                .flatten()
                .filter(|&p| p < doc.pages.len())
            {
                let key = TileKey::backdrop(doc, page);
                if self.cache.touch(&key).is_none() && !ahead.contains(&key) {
                    ahead.push(key);
                }
            }
        }
        wanted.extend(ahead);
        if !self.search.query.trim().is_empty() {
            wanted.extend(
                (0..self.page_count())
                    .filter(|p| {
                        !self.texts.contains_key(p)
                            && !self.text_failed.contains(p)
                            && !visible_pages.contains(p)
                    })
                    .map(TileKey::text),
            );
        }
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.submit(doc, &wanted);
        }
        self.cache.trim(CACHE_LIMIT);
        // One zoom step per wheel notch (touchpads add up their small steps).
        let step = 1.25_f32.powf(self.zoom_speed);
        for (delta, pointer, by_button) in ctrl_wheel {
            if by_button {
                self.press_zoomed = true;
            }
            if self.zoom_wheel.signum() != delta.signum() {
                self.zoom_wheel = 0.0;
            }
            self.zoom_wheel += delta;
            while self.zoom_wheel.abs() >= WHEEL_NOTCH * 0.99 {
                let zoom_in = self.zoom_wheel > 0.0;
                self.zoom_wheel -= WHEEL_NOTCH * self.zoom_wheel.signum();
                let zoom = if zoom_in {
                    self.zoom * step
                } else {
                    self.zoom / step
                };
                self.set_zoom(zoom, Some(pointer));
            }
        }
        if wheel != Vec2::ZERO {
            self.wheel(wheel);
        }
    }

    /// Rectangle of tile `key` (of size `size` device pixels) on a page drawn at `page_rect`.
    fn tile_rect(&self, page_rect: Rect, key: &TileKey, size: (u32, u32)) -> Rect {
        let factor = self.points_per_pt() / key.scale();
        Rect::from_min_size(
            page_rect.min + vec2(key.x as f32, key.y as f32) * factor,
            vec2(size.0 as f32, size.1 as f32) * factor,
        )
    }

    /// Draw one page: white sheet, preview, sharp tiles, then search hits,
    /// selection and marker lines. Missing rasters go to `wanted`.
    #[allow(clippy::too_many_arguments)]
    fn draw_page(
        &mut self,
        painter: &egui::Painter,
        page: usize,
        page_rect: Rect,
        clip: Rect,
        ppp: f32,
        device_scale: f32,
        wanted: &mut Vec<TileKey>,
    ) {
        let Some(doc) = self.doc.as_ref() else { return };
        let points_per_pt = self.points_per_pt();
        painter.rect_filled(page_rect, 0.0, Color32::WHITE);
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let backdrop_key = TileKey::backdrop(doc, page);
        match self.cache.touch(&backdrop_key) {
            Some(backdrop) => {
                painter.image(backdrop.texture.id(), page_rect, uv, Color32::WHITE);
            }
            None => wanted.insert(0, backdrop_key),
        }
        let visible = page_rect.intersect(clip);
        if visible.is_positive() {
            // Coarser or older-zoom tiles first, so something shows while zooming.
            let mut others: Vec<(TileKey, Rect, egui::TextureId)> = self
                .cache
                .tiles
                .iter()
                .filter(|(k, _)| {
                    k.page == page
                        && k.kind == KeyKind::Tile
                        && k.scale_bits != device_scale.to_bits()
                })
                .map(|(k, t)| (*k, self.tile_rect(page_rect, k, t.size), t.texture.id()))
                .filter(|(_, r, _)| r.intersects(visible))
                .collect();
            others.sort_by(|a, b| a.0.scale().total_cmp(&b.0.scale()));
            for (key, rect, texture) in others {
                painter.image(texture, rect, uv, Color32::WHITE);
                self.cache.touch(&key);
            }
            let view = [
                (visible.min.x - page_rect.min.x) * ppp,
                (visible.min.y - page_rect.min.y) * ppp,
                (visible.max.x - page_rect.min.x) * ppp,
                (visible.max.y - page_rect.min.y) * ppp,
            ];
            let page_px = page_device_pixels(doc, page, device_scale);
            for (x, y) in visible_tiles(page_px, view) {
                let key = TileKey::tile(page, device_scale, x, y);
                match self.cache.touch(&key).map(|t| (t.texture.id(), t.size)) {
                    Some((texture, size)) => {
                        let rect = self.tile_rect(page_rect, &key, size);
                        painter.image(texture, rect, uv, Color32::WHITE);
                    }
                    None => wanted.push(key),
                }
            }
        }
        let to_screen = |r: [f32; 4]| {
            Rect::from_min_max(
                page_rect.min + vec2(r[0], r[1]) * points_per_pt,
                page_rect.min + vec2(r[2], r[3]) * points_per_pt,
            )
        };
        // Search matches, the current one stronger.
        if let (Some(text), Some(matches)) = (self.texts.get(&page), self.search.matches.get(&page))
        {
            for (index, range) in matches.iter().enumerate() {
                let current = self.search.current == Some((page, index));
                let fill = if current {
                    Color32::from_rgba_unmultiplied(255, 140, 0, 120)
                } else {
                    Color32::from_rgba_unmultiplied(255, 230, 0, 100)
                };
                for r in text.line_rects(range.clone()) {
                    let rect = to_screen(r).expand(1.0);
                    painter.rect_filled(rect, 1.0, fill);
                    if current {
                        painter.rect_stroke(
                            rect,
                            1.0,
                            Stroke::new(1.5, Color32::from_rgb(255, 120, 0)),
                            StrokeKind::Outside,
                        );
                    }
                }
            }
        }
        // Selected text.
        if let Some(selection) = self.selection.as_ref().filter(|s| s.page == page)
            && let Some(text) = self.texts.get(&page)
        {
            for r in text.glyph_rects(&selection.glyphs) {
                painter.rect_filled(
                    to_screen(r),
                    0.0,
                    Color32::from_rgba_unmultiplied(0, 120, 215, 90),
                );
            }
        }
        // Marker lines.
        let drawing = self.drawing.iter().filter(|_| self.drawing_page == page);
        let strokes = self.strokes.get(&page).into_iter().flatten().chain(drawing);
        for stroke in strokes {
            let (_, color, width) = PENS[stroke.pen];
            let points: Vec<Pos2> = stroke
                .points
                .iter()
                .map(|p| page_rect.min + vec2(p[0], p[1]) * points_per_pt)
                .collect();
            let stroke_width = (width * points_per_pt).max(1.0);
            if points.len() == 1 {
                painter.circle_filled(points[0], stroke_width / 2.0, color);
            } else {
                painter.add(egui::Shape::line(points, Stroke::new(stroke_width, color)));
            }
        }
        painter.rect_stroke(
            page_rect,
            0.0,
            Stroke::new(1.0, hex(0x283039)),
            StrokeKind::Outside,
        );
    }

    /// Ask for the rasters of the part of a page about to scroll into view.
    fn prefetch_page(
        &mut self,
        page: usize,
        page_rect: Rect,
        reach: Rect,
        ppp: f32,
        device_scale: f32,
        ahead: &mut Vec<TileKey>,
    ) {
        let Some(doc) = self.doc.as_ref() else { return };
        let backdrop = TileKey::backdrop(doc, page);
        if self.cache.touch(&backdrop).is_none() {
            ahead.push(backdrop);
        }
        let near = page_rect.intersect(reach);
        if !near.is_positive() {
            return;
        }
        let view = [
            (near.min.x - page_rect.min.x) * ppp,
            (near.min.y - page_rect.min.y) * ppp,
            (near.max.x - page_rect.min.x) * ppp,
            (near.max.y - page_rect.min.y) * ppp,
        ];
        let page_px = page_device_pixels(doc, page, device_scale);
        for (x, y) in visible_tiles(page_px, view) {
            let key = TileKey::tile(page, device_scale, x, y);
            if self.cache.touch(&key).is_none() {
                ahead.push(key);
            }
        }
    }

    /// Mouse handling for the three tools.
    fn interact(&mut self, ui: &egui::Ui, response: &egui::Response) {
        let scale = self.points_per_pt();
        let rects = self.page_rects.clone();
        // Held a button to zoom: letting go is not a click (no dot, no menu).
        let zoomed = self.press_zoomed;
        // PDF coordinates of a screen point on `page`.
        let to_page = |page: usize, p: Pos2| {
            let origin = rects.get(page).map_or(Pos2::ZERO, |r| r.min);
            let v = (p - origin) / scale;
            [v.x, v.y]
        };
        // The page under a screen point (nearest in the gap between two pages).
        let page_under = |p: Pos2| {
            rects
                .iter()
                .position(|r| r.contains(p))
                .or_else(|| (!rects.is_empty()).then(|| page_at_y(&rects, p.y)))
        };
        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        if response.double_clicked()
            && self.tool != Tool::Marker
            && let Some(p) = pointer
            && let Some(page) = page_under(p)
        {
            self.select_word_at(page, to_page(page, p));
            return;
        }
        match self.tool {
            Tool::Hand => {
                if response.hovered() {
                    ui.ctx().set_cursor_icon(if response.dragged() {
                        egui::CursorIcon::Grabbing
                    } else {
                        egui::CursorIcon::Grab
                    });
                }
                if response.dragged() {
                    self.scroll_to(self.scroll_offset - response.drag_delta() * self.drag_speed);
                }
                if response.clicked() && !zoomed {
                    self.selection = None;
                }
            }
            Tool::Select => {
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                }
                if response.drag_started()
                    && let Some(p) = pointer
                    && let Some(page) = page_under(p)
                {
                    let at = to_page(page, p);
                    self.selection = self
                        .texts
                        .get(&page)
                        .and_then(|t| t.nearest(at[0], at[1]))
                        .map(|anchor| Selection {
                            page,
                            anchor,
                            glyphs: vec![anchor],
                        });
                } else if response.dragged()
                    && let Some(p) = pointer
                    && let Some(page) = self.selection.as_ref().map(|s| s.page)
                {
                    self.extend_selection(to_page(page, p));
                } else if response.clicked() && !zoomed {
                    self.selection = None;
                }
            }
            Tool::Marker => {
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                }
                if response.drag_started()
                    && let Some(p) = pointer
                    && let Some(page) = page_under(p)
                {
                    self.drawing_page = page;
                    self.drawing = Some(InkStroke {
                        points: vec![to_page(page, p)],
                        pen: self.pen,
                    });
                } else if response.dragged()
                    && let (Some(p), Some(stroke)) = (pointer, self.drawing.as_mut())
                {
                    let at = to_page(self.drawing_page, p);
                    let last = stroke.points[stroke.points.len() - 1];
                    if (at[0] - last[0]).hypot(at[1] - last[1]) * scale > 1.5 {
                        stroke.points.push(at);
                    }
                }
                if zoomed && (response.drag_stopped() || response.clicked()) {
                    self.drawing = None;
                } else if (response.drag_stopped() || response.clicked())
                    && let Some(p) = pointer
                {
                    let stroke = match self.drawing.take() {
                        Some(stroke) => Some((self.drawing_page, stroke)),
                        None => page_under(p).map(|page| {
                            (
                                page,
                                InkStroke {
                                    points: vec![to_page(page, p)],
                                    pen: self.pen,
                                },
                            )
                        }),
                    };
                    if let Some((page, stroke)) = stroke {
                        self.strokes.entry(page).or_default().push(stroke);
                        self.stroke_pages.push(page);
                    }
                }
            }
        }
        let copy = self.selected_text();
        let page = self.page;
        let has_strokes = self.strokes.get(&page).is_some_and(|s| !s.is_empty());
        if zoomed {
            return;
        }
        response.context_menu(|ui| {
            ui.set_min_width(200.0);
            // Pointer mode, same as the buttons above the page.
            for (tool, label, key) in [
                (Tool::Hand, "✋  Move", "H"),
                (Tool::Select, "𝐈  Select Text", "T"),
                (Tool::Marker, "✏  Marker", "M"),
            ] {
                if ui
                    .add(egui::Button::selectable(self.tool == tool, label).shortcut_text(key))
                    .clicked()
                {
                    self.tool = tool;
                    ui.close();
                }
            }
            ui.separator();
            if ui
                .add_enabled(
                    copy.is_some(),
                    egui::Button::new("Copy").shortcut_text("Ctrl+C"),
                )
                .clicked()
            {
                if let Some(text) = &copy {
                    ui.ctx().copy_text(text.clone());
                }
                ui.close();
            }
            if let Some(text) = copy.as_ref().filter(|t| t.chars().count() <= 64)
                && ui
                    .button(format!("Search for \"{}\"", text.trim()))
                    .clicked()
            {
                self.set_query(text.trim().to_owned());
                ui.close();
            }
            if !self.standalone {
                ui.separator();
                let reference = copy.as_deref().and_then(reference_from_selection);
                let label = |kind: &str| match &reference {
                    Some(name) => format!("{kind}  \"{name}\""),
                    None => kind.to_owned(),
                };
                if ui
                    .add_enabled(
                        reference.is_some(),
                        egui::Button::new(label("🔍 Find in Parts")),
                    )
                    .on_disabled_hover_text("Select a part name first (double-click it)")
                    .clicked()
                {
                    if let Some(name) = &reference {
                        self.events.push(SchematicEvent::FindPart(name.clone()));
                    }
                    ui.close();
                }
                if ui
                    .add_enabled(
                        reference.is_some(),
                        egui::Button::new(label("🔍 Find in Nets")),
                    )
                    .on_disabled_hover_text("Select a net name first (double-click it)")
                    .clicked()
                {
                    if let Some(name) = &reference {
                        self.events.push(SchematicEvent::FindNet(name.clone()));
                    }
                    ui.close();
                }
            }
            ui.separator();
            if ui
                .add_enabled(
                    has_strokes,
                    egui::Button::new("Undo Marker Line").shortcut_text("Ctrl+Z"),
                )
                .clicked()
            {
                self.undo_stroke();
                ui.close();
            }
            if ui
                .add_enabled(has_strokes, egui::Button::new("Clear Marker on Page"))
                .clicked()
            {
                self.clear_strokes();
                ui.close();
            }
        });
    }

    /// Automated checks only (`--snapshot`): wheel notches, positive is up.
    pub fn qa_wheel(&mut self, notches: f32) {
        self.wheel(vec2(0.0, notches * WHEEL_NOTCH));
    }

    pub fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
    }

    /// Automated checks only (`--snapshot`): select the word under the current search match.
    pub fn qa_select_match_word(&mut self) {
        let Some((page, index)) = self.search.current else {
            return;
        };
        let rect = self
            .texts
            .get(&page)
            .zip(self.search.matches.get(&page).and_then(|m| m.get(index)))
            .and_then(|(t, r)| t.line_rects(r.clone()).first().copied());
        if let Some(r) = rect {
            self.search.current = None;
            self.search.query.clear();
            self.search.matches.clear();
            self.select_word_at(page, [r[0] + 1.0, (r[1] + r[3]) / 2.0]);
        }
    }

    /// Automated checks only (`--snapshot`): draw a marker line in PDF points.
    pub fn qa_stroke(&mut self, pen: usize, points: Vec<[f32; 2]>) {
        self.strokes.entry(self.page).or_default().push(InkStroke {
            points,
            pen: pen.min(PENS.len() - 1),
        });
        self.stroke_pages.push(self.page);
    }
}

/// The page shown at content height `y` (a gap counts for the nearer page).
fn page_at_y(rects: &[Rect], y: f32) -> usize {
    rects
        .partition_point(|r| r.max.y + PAGE_GAP / 2.0 < y)
        .min(rects.len().saturating_sub(1))
}

/// One frame of smooth scrolling: move part of the way to `target`; `true` once there.
fn glide_step(current: Vec2, target: Vec2, dt: f32) -> (Vec2, bool) {
    let share = 1.0 - (-dt.clamp(0.001, 0.05) / GLIDE_SECONDS).exp();
    let next = current + (target - current) * share;
    if (target - next).length() < 0.5 {
        (target, true)
    } else {
        (next, false)
    }
}

fn small_button(ui: &mut egui::Ui, label: &str, width: f32) -> egui::Response {
    theme::text_button(ui, label, vec2(width, 26.0), false, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdfcraft_render::TextGlyph;

    #[test]
    fn selected_text_becomes_a_board_reference() {
        assert_eq!(reference_from_selection("PQ605").as_deref(), Some("PQ605"));
        assert_eq!(
            reference_from_selection("  (PQ605), ").as_deref(),
            Some("PQ605")
        );
        assert_eq!(reference_from_selection("+3VSB.").as_deref(), Some("+3VSB"));
        assert_eq!(
            reference_from_selection("PCH_1.05V").as_deref(),
            Some("PCH_1.05V")
        );
        assert_eq!(
            reference_from_selection("U6000 AON6403").as_deref(),
            Some("U6000")
        );
        assert_eq!(
            reference_from_selection("\"-SLP_S3#\"").as_deref(),
            Some("-SLP_S3#")
        );
        assert_eq!(reference_from_selection(" ( ) "), None);
    }

    #[test]
    fn find_in_schematic_searches_whole_words() {
        let mut viewer = SchematicViewer::default();
        viewer.find_reference(" C1 ");
        assert_eq!(viewer.search_query(), "C1");
        assert!(viewer.search_whole_words());
        let page = PageText {
            glyphs: Vec::new(),
            ..Default::default()
        };
        assert!(page.find_opts("C1", false, true).is_empty());
    }

    #[test]
    fn cache_evicts_oldest_unseen_rasters_within_the_limit() {
        let ctx = egui::Context::default();
        let texture = |name: &str| {
            ctx.load_texture(
                name,
                egui::ColorImage::filled([4, 4], Color32::WHITE),
                egui::TextureOptions::LINEAR,
            )
        };
        let mut cache = TileCache::default();
        for (frame, x) in [(1, 0), (2, 512), (3, 1024)] {
            cache.frame = frame;
            cache.insert(TileKey::tile(0, 2.0, x, 0), texture("t"), (512, 512));
        }
        assert_eq!((cache.len(), cache.bytes()), (3, 3 * 512 * 512 * 4));
        cache.frame = 4;
        cache.touch(&TileKey::tile(0, 2.0, 0, 0));
        cache.trim(2 * 512 * 512 * 4);
        assert!(
            cache.tiles.contains_key(&TileKey::tile(0, 2.0, 0, 0)),
            "drawn this frame"
        );
        assert!(
            !cache.tiles.contains_key(&TileKey::tile(0, 2.0, 512, 0)),
            "least recently used"
        );
        assert_eq!(cache.len(), 2);
        let _ = ctx.run_ui(Default::default(), |_| {}).textures_delta;
    }

    #[test]
    fn zoom_keeps_the_point_under_the_cursor() {
        let mut viewer = SchematicViewer {
            viewport: vec2(790.0, 490.0),
            body: Rect::from_min_size(pos2(100.0, 50.0), vec2(800.0, 500.0)),
            scroll_offset: vec2(300.0, 1400.0),
            ..three_pages()
        };
        let cursor = pos2(400.0, 250.0);
        let point_under = |viewer: &SchematicViewer, offset: Vec2| {
            let (rects, _) = viewer.layout(viewer.zoom);
            let content = offset + (cursor - viewer.body.min);
            let page = page_at_y(&rects, content.y);
            (
                page,
                (content - rects[page].min.to_vec2()) / viewer.points_per_pt(),
            )
        };
        let before = point_under(&viewer, viewer.scroll_offset);
        assert_eq!(before.0, 1, "the cursor is over the second page");
        viewer.set_zoom(2.0, Some(cursor));
        let after = point_under(&viewer, viewer.pending_scroll.unwrap());
        assert_eq!(after.0, before.0);
        assert!((after.1 - before.1).length() < 1e-3, "{before:?} {after:?}");
    }

    fn three_pages() -> SchematicViewer {
        SchematicViewer {
            doc: Some(SchematicDocument {
                path: PathBuf::new(),
                name: "x.pdf".into(),
                bytes: Default::default(),
                pages: vec![(842.0, 595.0); 3],
            }),
            ..SchematicViewer::default()
        }
    }

    #[test]
    fn pages_are_laid_out_one_under_another() {
        let viewer = SchematicViewer {
            viewport: vec2(1000.0, 500.0),
            ..three_pages()
        };
        let (rects, content) = viewer.layout(1.0);
        let height = 595.0 * 140.0 / 72.0;
        assert_eq!(rects.len(), 3);
        for (i, rect) in rects.iter().enumerate() {
            let top = PAGE_MARGIN + i as f32 * (height + PAGE_GAP);
            assert!(
                (rect.min.y - top).abs() < 1e-2,
                "page {i} at {}",
                rect.min.y
            );
        }
        assert!((content.y - (3.0 * height + 2.0 * PAGE_GAP + 2.0 * PAGE_MARGIN)).abs() < 1e-2);
        // Which page is where: a gap belongs to the nearer page.
        assert_eq!(page_at_y(&rects, 0.0), 0);
        assert_eq!(page_at_y(&rects, rects[0].max.y + 1.0), 0);
        assert_eq!(page_at_y(&rects, rects[1].min.y - 1.0), 1);
        assert_eq!(page_at_y(&rects, rects[2].center().y), 2);
        assert_eq!(page_at_y(&rects, 1e9), 2);
    }

    #[test]
    fn wheel_scrolls_continuously_across_pages_and_glides() {
        let mut viewer = SchematicViewer {
            viewport: vec2(1000.0, 500.0),
            body: Rect::from_min_size(Pos2::ZERO, vec2(1010.0, 510.0)),
            ..three_pages()
        };
        let (rects, _) = viewer.layout(1.0);
        // At the very bottom of page 1, a notch down simply keeps scrolling into page 2.
        viewer.scroll_offset = vec2(0.0, rects[0].max.y - 500.0);
        viewer.wheel(vec2(0.0, -WHEEL_NOTCH));
        let target = viewer.scroll_target.unwrap();
        assert_eq!(target.y, viewer.scroll_offset.y + WHEEL_NOTCH);
        assert!(viewer.pending_scroll.is_none(), "no instant jump");
        // Fast wheeling adds up instead of restarting from where the glide is.
        viewer.wheel(vec2(0.0, -WHEEL_NOTCH));
        assert_eq!(viewer.scroll_target.unwrap().y, target.y + WHEEL_NOTCH);
        // The glide moves smoothly and settles in a fraction of a second.
        let goal = viewer.scroll_target.unwrap();
        let mut at = viewer.scroll_offset;
        let mut steps = Vec::new();
        for _ in 0..60 {
            let (next, arrived) = glide_step(at, goal, 1.0 / 60.0);
            steps.push(next.y - at.y);
            at = next;
            if arrived {
                break;
            }
        }
        assert_eq!(at, goal);
        assert!(
            steps.len() <= 30,
            "settles within half a second ({} frames)",
            steps.len()
        );
        let (last, easing) = steps.split_last().unwrap();
        assert!(
            easing.windows(2).all(|w| w[1] <= w[0] + 1e-3),
            "eases out, never jumps ahead"
        );
        assert!(*last < 1.0, "the final snap is below a pixel");
        assert!(
            steps[0] < WHEEL_NOTCH,
            "first frame moves only part of the way"
        );
        // Targets stay inside the document.
        viewer.wheel(vec2(0.0, 1e6));
        assert_eq!(viewer.scroll_target.unwrap().y, 0.0);
        viewer.wheel(vec2(0.0, -1e7));
        assert_eq!(viewer.scroll_target.unwrap().y, viewer.max_scroll(1.0).y);
    }

    #[test]
    fn mouse_options_change_scroll_distance_drag_and_smoothness() {
        let mut viewer = SchematicViewer {
            viewport: vec2(1000.0, 500.0),
            scroll_offset: vec2(0.0, 300.0),
            ..three_pages()
        };
        viewer.scroll_speed = 2.0;
        viewer.wheel(vec2(0.0, -WHEEL_NOTCH));
        assert_eq!(viewer.scroll_target.unwrap().y, 300.0 + 2.0 * WHEEL_NOTCH);
        // Smooth scrolling off: each notch moves at once.
        viewer.scroll_target = None;
        viewer.smooth_scroll = false;
        viewer.scroll_speed = 0.5;
        viewer.wheel(vec2(0.0, -WHEEL_NOTCH));
        assert!(viewer.scroll_target.is_none());
        assert_eq!(viewer.pending_scroll.unwrap().y, 300.0 + 0.5 * WHEEL_NOTCH);
    }

    #[test]
    fn right_click_menu_switches_the_pointer_mode() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut viewer = SchematicViewer {
            viewport: vec2(1000.0, 500.0),
            ..three_pages()
        };
        let run = |viewer: &mut SchematicViewer, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100.0, 700.0))),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| viewer.show(ui))
        };
        let click = |pos: Pos2, button: egui::PointerButton| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        run(&mut viewer, vec![]);
        run(&mut viewer, vec![]);
        assert_eq!(viewer.tool, Tool::Hand);
        // Right-click on the page opens the menu with the three modes.
        run(
            &mut viewer,
            click(pos2(500.0, 400.0), egui::PointerButton::Secondary),
        );
        let output = run(&mut viewer, vec![]);
        let item = |label: &str| {
            output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.pos + text.galley.size() / 2.0)
                    }
                    _ => None,
                })
        };
        let marker = item("✏  Marker").expect("Marker in the context menu");
        assert!(item("✋  Move").is_some() && item("𝐈  Select Text").is_some());
        run(&mut viewer, click(marker, egui::PointerButton::Primary));
        assert_eq!(viewer.tool, Tool::Marker);
    }

    /// A page whose only text is `word` at (x, y) in PDF points, glyphs 6 pt wide.
    fn page_with_word(word: &str, x: f32, y: f32) -> PageText {
        let glyphs: Vec<TextGlyph> = word
            .chars()
            .enumerate()
            .map(|(i, c)| {
                let x0 = x + i as f32 * 6.0;
                TextGlyph {
                    text: c.to_string(),
                    rect: [x0, y, x0 + 6.0, y + 8.0],
                    quad: [[x0, y + 8.0], [x0 + 6.0, y + 8.0], [x0 + 6.0, y], [x0, y]],
                    direction: [1.0, 0.0],
                }
            })
            .collect();
        PageText {
            line_of: vec![0; glyphs.len()],
            space_before: vec![false; glyphs.len()],
            glyphs,
            truncated: false,
        }
    }

    #[test]
    fn find_in_schematic_zooms_in_and_centres_the_part() {
        let mut viewer = SchematicViewer {
            viewport: vec2(1000.0, 500.0),
            body: Rect::from_min_size(Pos2::ZERO, vec2(1010.0, 510.0)),
            ..three_pages()
        };
        viewer
            .texts
            .insert(1, Arc::new(page_with_word("PQS1", 400.0, 300.0)));
        viewer.find_reference("PQS1");
        viewer.tick(&egui::Context::default());
        assert_eq!(viewer.zoom, FIND_ZOOM, "zoomed in to 400 %");
        assert_eq!(viewer.page, 1);
        // The part sits in the middle of the view.
        let offset = viewer.pending_scroll.expect("jumps to the part");
        let (rects, _) = viewer.layout(FIND_ZOOM);
        let scale = viewer.points_per_pt();
        let part = rects[1].min.to_vec2() + vec2(400.0 + 12.0, 304.0) * scale;
        let on_screen = part - offset;
        assert!(
            (on_screen - vec2(500.0, 250.0)).length() < 1.0,
            "{on_screen:?}"
        );

        // Searching by typing keeps the zoom the user chose.
        let mut typed = SchematicViewer {
            viewport: vec2(1000.0, 500.0),
            body: Rect::from_min_size(Pos2::ZERO, vec2(1010.0, 510.0)),
            ..three_pages()
        };
        typed
            .texts
            .insert(1, Arc::new(page_with_word("PQS1", 400.0, 300.0)));
        typed.set_query("PQS1".into());
        typed.tick(&egui::Context::default());
        assert_eq!(typed.zoom, 1.0);
        assert_eq!(typed.page, 1);
    }

    #[test]
    fn find_in_schematic_reports_a_miss_once_every_page_is_searched() {
        let mut viewer = SchematicViewer {
            viewport: vec2(1000.0, 500.0),
            ..three_pages()
        };
        // Two of three pages read so far: no verdict yet.
        for page in 0..2 {
            viewer
                .texts
                .insert(page, Arc::new(page_with_word("PQ1", 100.0, 100.0)));
        }
        viewer.find_reference("ZZ99");
        viewer.tick(&egui::Context::default());
        assert!(viewer.take_events().is_empty(), "still searching page 3");
        viewer.text_failed.insert(2);
        viewer.tick(&egui::Context::default());
        assert_eq!(
            viewer.take_events(),
            [SchematicEvent::NotFound("ZZ99".into())]
        );
        viewer.tick(&egui::Context::default());
        assert!(viewer.take_events().is_empty(), "reported only once");
        // A search typed by hand never pops the message.
        viewer.set_query("ZZ98".into());
        viewer.tick(&egui::Context::default());
        assert!(viewer.take_events().is_empty());
    }

    #[test]
    fn holding_a_mouse_button_turns_the_wheel_into_zoom() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut viewer = SchematicViewer {
            viewport: vec2(1000.0, 500.0),
            ..three_pages()
        };
        let at = pos2(500.0, 400.0);
        let run = |viewer: &mut SchematicViewer, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100.0, 700.0))),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| viewer.show(ui))
        };
        let button = |button, pressed| egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let wheel = |unit, y: f32, modifiers| egui::Event::MouseWheel {
            unit,
            delta: vec2(0.0, y),
            modifiers,
            phase: egui::TouchPhase::Move,
        };
        let has_text = |output: &egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .any(|c| matches!(&c.shape, egui::Shape::Text(t) if t.galley.text() == label))
        };
        run(&mut viewer, vec![egui::Event::PointerMoved(at)]);
        run(&mut viewer, vec![]);

        // Right button held + wheel up: zoom in; letting go opens no menu.
        run(
            &mut viewer,
            vec![button(egui::PointerButton::Secondary, true)],
        );
        run(
            &mut viewer,
            vec![wheel(
                egui::MouseWheelUnit::Line,
                1.0,
                egui::Modifiers::NONE,
            )],
        );
        assert!((viewer.zoom - 1.25).abs() < 1e-4, "zoom {}", viewer.zoom);
        run(
            &mut viewer,
            vec![button(egui::PointerButton::Secondary, false)],
        );
        let output = run(&mut viewer, vec![]);
        assert!(!has_text(&output, "Copy"), "no context menu after zooming");

        // Left button held + wheel down: zoom out; in Marker mode no dot is left.
        viewer.tool = Tool::Marker;
        run(
            &mut viewer,
            vec![button(egui::PointerButton::Primary, true)],
        );
        run(
            &mut viewer,
            vec![wheel(
                egui::MouseWheelUnit::Line,
                -1.0,
                egui::Modifiers::NONE,
            )],
        );
        assert!((viewer.zoom - 1.0).abs() < 1e-4, "zoom {}", viewer.zoom);
        run(
            &mut viewer,
            vec![button(egui::PointerButton::Primary, false)],
        );
        run(&mut viewer, vec![]);
        assert!(viewer.strokes.values().all(Vec::is_empty), "no marker dot");

        // A plain wheel still scrolls; Ctrl + wheel still zooms.
        run(
            &mut viewer,
            vec![wheel(
                egui::MouseWheelUnit::Line,
                -1.0,
                egui::Modifiers::NONE,
            )],
        );
        assert_eq!(viewer.zoom, 1.0);
        assert!(viewer.scroll_target.is_some(), "plain wheel scrolls");
        run(
            &mut viewer,
            vec![wheel(
                egui::MouseWheelUnit::Line,
                1.0,
                egui::Modifiers::COMMAND,
            )],
        );
        assert!((viewer.zoom - 1.25).abs() < 1e-4);

        // A touchpad's small steps add up to one zoom step per notch.
        run(
            &mut viewer,
            vec![button(egui::PointerButton::Secondary, true)],
        );
        for _ in 0..4 {
            run(
                &mut viewer,
                vec![wheel(
                    egui::MouseWheelUnit::Point,
                    10.0,
                    egui::Modifiers::NONE,
                )],
            );
        }
        assert!(
            (viewer.zoom - 1.25).abs() < 1e-4,
            "40 px is less than a notch"
        );
        run(
            &mut viewer,
            vec![wheel(
                egui::MouseWheelUnit::Point,
                10.0,
                egui::Modifiers::NONE,
            )],
        );
        assert!((viewer.zoom - 1.5625).abs() < 1e-3, "zoom {}", viewer.zoom);
        viewer.set_zoom(4.0, None);
        run(
            &mut viewer,
            vec![wheel(
                egui::MouseWheelUnit::Line,
                1.0,
                egui::Modifiers::NONE,
            )],
        );
        assert_eq!(viewer.zoom_percent(), 500);
        run(
            &mut viewer,
            vec![wheel(
                egui::MouseWheelUnit::Line,
                3.0,
                egui::Modifiers::NONE,
            )],
        );
        assert_eq!(viewer.zoom_percent(), 600);
        run(
            &mut viewer,
            vec![button(egui::PointerButton::Secondary, false)],
        );
    }

    #[test]
    fn page_buttons_glide_to_the_page_top() {
        let mut viewer = SchematicViewer {
            viewport: vec2(1000.0, 500.0),
            ..three_pages()
        };
        let (rects, _) = viewer.layout(1.0);
        viewer.next_page();
        assert_eq!((viewer.page, viewer.page_text.as_str()), (1, "2"));
        assert_eq!(
            viewer.scroll_target.unwrap().y,
            rects[1].min.y - PAGE_MARGIN
        );
        // A second press while gliding goes one further, not back.
        viewer.next_page();
        assert_eq!(viewer.page, 2);
        viewer.prev_page();
        assert_eq!(viewer.page, 1);
        assert!(viewer.busy(), "gliding keeps the frame loop running");
    }

    #[test]
    fn search_steps_through_matches_across_pages() {
        let mut search = Search {
            query: "GND".into(),
            ..Search::default()
        };
        search.matches.insert(4, vec![0..3, 10..13]);
        search.matches.insert(9, std::iter::once(5..8).collect());
        assert_eq!(search.total(), 3);
        search.step(true);
        assert_eq!((search.current, search.ordinal()), (Some((4, 0)), Some(1)));
        search.step(true);
        search.step(true);
        assert_eq!((search.current, search.ordinal()), (Some((9, 0)), Some(3)));
        search.step(true);
        assert_eq!(search.current, Some((4, 0)), "wraps to the first match");
        search.step(false);
        assert_eq!(search.current, Some((9, 0)), "and back to the last");
    }

    #[test]
    fn requested_scroll_offsets_never_leave_the_document() {
        let mut viewer = three_pages();
        viewer.body = Rect::from_min_size(pos2(0.0, 0.0), vec2(1090.0, 460.0));
        viewer.viewport = vec2(1080.0, 450.0);
        let height = 595.0 * 140.0 / 72.0;
        let bottom = viewer.max_scroll(1.0).y;
        assert!(
            (bottom - (3.0 * height + 2.0 * PAGE_GAP + 2.0 * PAGE_MARGIN - 450.0)).abs() < 1e-2
        );
        viewer.scroll_to(vec2(-50.0, 1e9));
        assert_eq!(viewer.pending_scroll, Some(vec2(0.0, bottom)));
        // Zooming out at the bottom stays inside the smaller document.
        viewer.scroll_offset = vec2(0.0, bottom);
        viewer.zoom = 4.0;
        viewer.set_zoom(0.4, None);
        let offset = viewer.pending_scroll.unwrap();
        let max = viewer.max_scroll(0.4);
        assert!(
            offset.x <= max.x && offset.y <= max.y,
            "{offset:?} > {max:?}"
        );
    }

    #[test]
    fn manual_zoom_stops_at_600_percent_and_preserves_fit_and_paging() {
        let mut viewer = SchematicViewer::default();
        for _ in 0..20 {
            viewer.zoom_in();
        }
        assert_eq!(viewer.zoom_percent(), 600);
        for _ in 0..20 {
            viewer.zoom_out();
        }
        assert!((viewer.zoom - 0.4).abs() < 1e-6);
        viewer.doc = Some(SchematicDocument {
            path: PathBuf::new(),
            name: "x.pdf".into(),
            bytes: Default::default(),
            pages: vec![(842.0, 595.0), (842.0, 595.0)],
        });
        viewer.fit_width(1209.0);
        assert!((viewer.zoom - 1169.0 / (842.0 * 140.0 / 72.0)).abs() < 1e-5);
        viewer.next_page();
        viewer.next_page();
        assert_eq!(
            (viewer.page, viewer.page_text.as_str()),
            (1, "2"),
            "no page after the last"
        );
        viewer.prev_page();
        assert_eq!(viewer.page, 0);
    }
}
