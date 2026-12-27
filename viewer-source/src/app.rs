//! Port of `MainWindow` (`app/ui/main_window.py`): menus, toolbar, tabs,
//! recent files, background loading, status bar and keyboard shortcuts.
use crate::ui::canvas::{BoardCanvas, CanvasEvent};
use crate::ui::dialogs::{self, Dialog, MouseSettings, OptionsState};
use crate::ui::home::{Home, HomeAction};
use crate::ui::overlay;
use crate::ui::schematic::{SchematicEvent, SchematicViewer};
use crate::ui::side_panel::{PanelEvent, SidePanel};
use crate::ui::theme::{self, BORDER, CYAN, MUTED, NEON, WINDOW, bold, hex, regular, semibold};
use crate::ui::toolbar::{Toolbar, ToolbarAction};
use boardviewer::document::Document;
use boardviewer::models::Layer;
use boardviewer::parsers::OPEN_FILTER;
use boardviewer::schematic::SchematicDocument;
use eframe::egui::{
    self, Align2, Color32, Context, Frame, Id, Key, Margin, Panel, Sense, Stroke, StrokeKind,
    TextureHandle, Ui, ViewportCommand, vec2,
};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Instant;

mod live_demo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Board,
    Schematic,
}

struct BoardTab {
    uid: u64,
    path: PathBuf,
    doc: Document,
    canvas: BoardCanvas,
    side: SidePanel,
    schematic: SchematicViewer,
    mode: ViewMode,
    /// "Find in Parts / Nets" from the schematic, run through the toolbar next frame.
    board_request: Option<BoardRequest>,
    /// Coming back from the schematic: clear the board's search boxes and selection.
    board_reset_pending: bool,
    /// A short "not found" message for the window to flash.
    toast: Option<String>,
}

/// A schematic → board lookup.
#[derive(Debug, Clone, PartialEq)]
enum BoardRequest {
    Part(String),
    Net(String),
}

/// The board's own spelling of `wanted`: an exact match, else a case-insensitive one.
fn resolve_name<'a>(
    names: impl Iterator<Item = &'a String> + Clone,
    wanted: &str,
) -> Option<String> {
    let wanted = wanted.trim();
    names
        .clone()
        .find(|name| name.as_str() == wanted)
        .or_else(|| {
            names
                .into_iter()
                .find(|name| name.eq_ignore_ascii_case(wanted))
        })
        .cloned()
}

struct Status {
    info: String,
    layer: String,
    zoom: String,
}

impl BoardTab {
    fn new(uid: u64, path: PathBuf, doc: Document, canvas: BoardCanvas) -> Self {
        let side = SidePanel::new(&doc);
        Self {
            uid,
            path,
            doc,
            canvas,
            side,
            schematic: SchematicViewer::default(),
            mode: ViewMode::Board,
            board_request: None,
            board_reset_pending: false,
            toast: None,
        }
    }

    /// Show the board. Arriving from the schematic starts a clean board session
    /// (search boxes, selection, net highlight and wiring cleared; zoom kept).
    fn enter_board(&mut self) {
        if self.mode != ViewMode::Board {
            self.board_reset_pending = true;
        }
        self.mode = ViewMode::Board;
    }

    /// Show the schematic. Arriving from the board starts a clean schematic session
    /// (no search, selection or marker strokes, zoom 100 %, same page).
    fn enter_schematic(&mut self) {
        if self.mode != ViewMode::Schematic {
            self.schematic.reset_session();
        }
        self.mode = ViewMode::Schematic;
    }

    /// Carry out a pending board reset; the toolbar's boxes belong to the window.
    fn apply_board_reset(&mut self, toolbar: &mut Toolbar, status: &mut Status) {
        if !std::mem::take(&mut self.board_reset_pending) {
            return;
        }
        toolbar.clear_selection();
        self.canvas.reset_selection();
        self.handle_canvas_events(toolbar, status);
        self.side.reset(&self.doc);
    }

    /// "Find in Schematic": search the PDF for `name` and show the schematic.
    fn find_in_schematic(&mut self, name: &str, status: &mut Status) {
        if !self.schematic.has_document() {
            status.info = "Open the schematic PDF first (Schematic tab below).".into();
            return;
        }
        self.enter_schematic();
        self.schematic.find_reference(name);
        status.info = format!("🔍 Searching schematic for \"{name}\"...");
    }

    /// `_set_view_mode("SCHEMATIC")`: without a PDF, ask for one and switch once it opens.
    fn show_schematic(&mut self, ctx: &Context, status: &mut Status) {
        if self.schematic.has_document() {
            self.enter_schematic();
            status.info = format!(
                "Schematic PDF Reader active ({} pages).",
                self.schematic.page_count()
            );
        } else {
            self.schematic.browse_pdf(ctx);
        }
    }

    fn show_board(&mut self, status: &mut Status) {
        self.enter_board();
        status.info = "BoardView layout active.".into();
    }

    fn handle_schematic_events(&mut self, status: &mut Status) {
        for event in self.schematic.take_events() {
            match event {
                SchematicEvent::CloseRequested => self.show_board(status),
                // Not on this board: say so and stay in the schematic.
                SchematicEvent::FindPart(name)
                    if resolve_name(self.doc.board.parts.keys(), &name).is_none() =>
                {
                    self.toast = Some(format!("Part not found on board: {name}"));
                    status.info = format!("Part \"{name}\" was not found on this board.");
                }
                SchematicEvent::FindNet(name)
                    if resolve_name(self.doc.board.nets.keys(), &name).is_none() =>
                {
                    self.toast = Some(format!("Net not found on board: {name}"));
                    status.info = format!("Net \"{name}\" was not found on this board.");
                }
                SchematicEvent::FindPart(name) => {
                    self.enter_board();
                    self.board_request = Some(BoardRequest::Part(name));
                }
                SchematicEvent::FindNet(name) => {
                    self.enter_board();
                    self.board_request = Some(BoardRequest::Net(name));
                }
                // Not in the PDF: back to the board as it was, with a message.
                SchematicEvent::NotFound(name) => {
                    self.toast = Some(format!("Not found in schematic: {name}"));
                    status.info = format!("\"{name}\" was not found in the schematic.");
                    if self.mode == ViewMode::Schematic {
                        self.mode = ViewMode::Board;
                    }
                }
            }
        }
    }

    fn handle_canvas_events(&mut self, toolbar: &mut Toolbar, status: &mut Status) {
        for event in self.canvas.take_events() {
            match event {
                CanvasEvent::PinSelected(pin) => {
                    let part = self.canvas.selected_part.clone();
                    toolbar.show_part(&self.doc.board, part.as_deref(), pin);
                    self.side.follow_pin(&self.doc, part.as_deref(), pin);
                }
                CanvasEvent::PartSelected(part) => {
                    toolbar.show_part(&self.doc.board, part.as_deref(), None);
                    self.side.show_part_pins(&self.doc, part.as_deref(), None)
                }
                CanvasEvent::NetSelected(net) => {
                    toolbar.nets.text.clone_from(&net);
                    if self.canvas.selected_part.is_none() {
                        self.side.show_net_pins(&self.doc, &net);
                    }
                }
                CanvasEvent::Hover(text) => {
                    if !text.is_empty() {
                        status.info = text;
                    }
                }
                CanvasEvent::LayerChanged(layer) => {
                    status.layer = format!("Side: {}", layer.name())
                }
                CanvasEvent::FindInSchematic(name) => self.find_in_schematic(&name, status),
                CanvasEvent::ZoomChanged => {
                    let percent =
                        (self.canvas.zoom / self.canvas.fit_zoom(&self.doc) * 100.0).round();
                    status.zoom = format!("Zoom: {percent}%");
                }
            }
        }
    }

    fn handle_panel_events(&mut self, toolbar: &mut Toolbar, status: &mut Status) {
        for event in self.side.take_events() {
            match event {
                PanelEvent::PartSelected(name) => {
                    self.canvas.select_part_by_name(&self.doc, &name, true)
                }
                PanelEvent::PinSelected(id) => self.canvas.select_pin(&self.doc, id, false),
                PanelEvent::NetPinSelected(id, center) => {
                    let layer = self.doc.board.pins[id].layer;
                    if matches!(layer, Layer::Top | Layer::Bottom) {
                        self.canvas.set_layer(layer);
                    }
                    self.canvas.select_pin(&self.doc, id, center);
                }
                PanelEvent::NetSelected(net) => {
                    self.canvas.select_net_by_name(&self.doc, &net, false)
                }
            }
            self.handle_canvas_events(toolbar, status);
        }
    }
}

/// A library entry can have a board with an optional schematic, or just a PDF.
enum DocumentTab {
    Board(BoardTab),
    Pdf {
        uid: u64,
        path: PathBuf,
        viewer: SchematicViewer,
    },
}

impl DocumentTab {
    fn name(&self) -> String {
        match self {
            Self::Board(tab) => tab.doc.board.name.clone(),
            Self::Pdf { path, .. } => file_name(path),
        }
    }
    fn board(&self) -> Option<&BoardTab> {
        match self {
            Self::Board(tab) => Some(tab),
            _ => None,
        }
    }
    fn board_mut(&mut self) -> Option<&mut BoardTab> {
        match self {
            Self::Board(tab) => Some(tab),
            _ => None,
        }
    }
    fn viewer_mut(&mut self) -> &mut SchematicViewer {
        match self {
            Self::Board(tab) => &mut tab.schematic,
            Self::Pdf { viewer, .. } => viewer,
        }
    }
    fn viewer(&self) -> &SchematicViewer {
        match self {
            Self::Board(tab) => &tab.schematic,
            Self::Pdf { viewer, .. } => viewer,
        }
    }
    fn shows_pdf(&self) -> bool {
        self.board()
            .is_none_or(|tab| tab.mode == ViewMode::Schematic)
    }
}

impl From<BoardTab> for DocumentTab {
    fn from(tab: BoardTab) -> Self {
        Self::Board(tab)
    }
}

/// Omitted slots are kept, never implicitly closed. Paths here are absolute.
#[derive(Default)]
struct OpenFiles {
    board: Option<PathBuf>,
    pdf: Option<PathBuf>,
    /// Present only for opens initiated from the user's computer.
    history_paths: Vec<PathBuf>,
}

struct PendingOpen {
    label: String,
    front: ViewMode,
    result: Receiver<Result<(Option<Document>, Option<SchematicDocument>), String>>,
    board_path: Option<PathBuf>,
    history_paths: Vec<PathBuf>,
}

pub struct BoardViewerApp {
    live_demo: Option<live_demo::LiveDemo>,
    updates: crate::ui::update::UpdateUi,
    pending_open: Option<PendingOpen>,
    replace_prompt: Option<(OpenFiles, String)>,
    loading_started: Instant,
    tabs: Vec<DocumentTab>,
    /// 0 is the Main (home) tab; 1.. are open documents.
    current: usize,
    next_uid: u64,
    home: Home,
    toolbar: Toolbar,
    status: Status,
    recents: Vec<String>,
    view_outline: bool,
    view_pins: bool,
    view_test_points: bool,
    dialog: Option<Dialog>,
    options: OptionsState,
    controls_tab: usize,
    error: Option<String>,
    last_error: Option<String>,
    watermark: Option<TextureHandle>,
    logo: Option<TextureHandle>,
    backend: String,
    /// Options → Mouse, applied to every board and schematic.
    mouse: MouseSettings,
    /// A short message in the middle of the window and when it appeared.
    toast: Option<(String, Instant)>,
}

/// `~/.boardviewer_settings.json`: the Mouse options.
fn settings_file() -> PathBuf {
    recents_file().with_file_name(".boardviewer_settings.json")
}

fn load_mouse_settings() -> MouseSettings {
    std::fs::read_to_string(settings_file())
        .ok()
        .and_then(|text| serde_json::from_str::<MouseSettings>(&text).ok())
        .unwrap_or_default()
        .clamped()
}

fn recents_file() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".boardviewer_recents.json")
}

/// Older versions stored online downloads alongside local files in Recent Files.
fn local_history_from_json(text: &str, cache: &Path) -> Vec<String> {
    let mut result = Vec::new();
    let models = cache.join("models");
    for item in serde_json::from_str::<Vec<serde_json::Value>>(text).unwrap_or_default() {
        if let Some(s) = item.as_str() {
            let path = Path::new(s);
            if path.is_absolute()
                && !path.starts_with(&models)
                && path.is_file()
                && !result.iter().any(|old: &String| old == s)
            {
                result.push(s.to_owned());
                if result.len() == 50 {
                    break;
                }
            }
        }
    }
    result
}

fn load_texture(ctx: &Context, name: &str, bytes: &[u8]) -> Option<TextureHandle> {
    let rgba = image::load_from_memory(bytes).ok()?.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ctx.load_texture(
        name,
        egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()),
        egui::TextureOptions::LINEAR,
    ))
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl BoardViewerApp {
    pub fn new(ctx: &Context, backend: String) -> Self {
        theme::apply(ctx);
        let recents = std::fs::read_to_string(recents_file())
            .ok()
            .map(|text| {
                local_history_from_json(&text, &boardviewer::library::client::library_dir())
            })
            .unwrap_or_default();
        Self {
            live_demo: None,
            updates: crate::ui::update::UpdateUi::on_launch(ctx),
            pending_open: None,
            replace_prompt: None,
            loading_started: Instant::now(),
            tabs: Vec::new(),
            current: 0,
            next_uid: 1,
            home: Home::default(),
            toolbar: Toolbar::new(ctx),
            status: Status {
                info: "Ready".into(),
                layer: "Side: TOP".into(),
                zoom: "Zoom: 100%".into(),
            },
            recents,
            view_outline: true,
            view_pins: true,
            view_test_points: false,
            dialog: None,
            toast: None,
            mouse: load_mouse_settings(),
            options: OptionsState::default(),
            controls_tab: 0,
            error: None,
            last_error: None,
            watermark: load_texture(ctx, "r1-watermark", include_bytes!("../assets/R1AILAB.png")),
            logo: load_texture(ctx, "r1-logo", include_bytes!("../assets/icon.ico")),
            backend,
        }
    }

    pub fn loading(&self) -> bool {
        self.pending_open.is_some()
            || self.tabs.iter().any(|t| t.viewer().busy())
            || self.home.busy()
    }

    /// The most recent load error (kept for automated checks).
    pub fn error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    fn save_recents(&self) {
        if cfg!(test) {
            return;
        }
        if let Ok(text) = serde_json::to_string_pretty(&self.recents) {
            let _ = std::fs::write(recents_file(), text);
        }
    }

    /// Pick up "not found" messages from the board tabs.
    fn collect_toasts(&mut self) {
        if let Some(text) = self
            .tabs
            .iter_mut()
            .filter_map(DocumentTab::board_mut)
            .find_map(|t| t.toast.take())
        {
            self.toast = Some((text, Instant::now()));
        }
    }

    /// The "not found" message: a small box in the middle of the window that
    /// fades out after about a second and a half.
    fn show_toast(&mut self, ctx: &Context) {
        const SHOWN: f32 = 1.2;
        const FADE: f32 = 0.4;
        let Some((text, since)) = &self.toast else {
            return;
        };
        let age = since.elapsed().as_secs_f32();
        if age > SHOWN + FADE {
            self.toast = None;
            return;
        }
        let alpha = if age < SHOWN {
            1.0
        } else {
            1.0 - (age - SHOWN) / FADE
        };
        let screen = ctx.content_rect();
        egui::Area::new(Id::new("not-found-toast"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .pivot(Align2::CENTER_CENTER)
            .fixed_pos(screen.center())
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                Frame::NONE
                    .fill(hex(0x1c1414))
                    .stroke(Stroke::new(1.5, Color32::from_rgb(244, 63, 94)))
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(22, 14))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(format!("⚠  {text}"))
                                .font(bold(15.0))
                                .color(Color32::from_rgb(255, 214, 220)),
                        );
                    });
            });
        ctx.request_repaint();
    }

    /// Apply and remember the Mouse options.
    fn save_mouse_settings(&mut self, mouse: MouseSettings) {
        self.mouse = mouse.clamped();
        if let Ok(text) = serde_json::to_string_pretty(&self.mouse) {
            let _ = std::fs::write(settings_file(), text);
        }
        self.status.info = "Options saved.".into();
    }

    /// Push the Mouse options into every board and schematic view.
    fn apply_mouse_settings(&mut self) {
        let mouse = self.mouse;
        for tab in &mut self.tabs {
            if let Some(board) = tab.board_mut() {
                board.canvas.drag_speed = f64::from(mouse.drag_speed);
                board.canvas.zoom_speed = f64::from(mouse.zoom_speed);
            }
            let viewer = tab.viewer_mut();
            viewer.scroll_speed = mouse.scroll_speed;
            viewer.drag_speed = mouse.drag_speed;
            viewer.zoom_speed = mouse.zoom_speed;
            viewer.smooth_scroll = mouse.smooth_scroll;
        }
    }

    fn add_recent(&mut self, path: &Path) {
        let path = absolute(path).to_string_lossy().into_owned();
        self.recents.retain(|p| p != &path);
        self.recents.insert(0, path);
        self.recents.truncate(50);
        self.save_recents();
    }

    fn set_title(&self, ctx: &Context, document: Option<&str>) {
        let title = match document {
            Some(name) => format!("{} - {name}", crate::DISPLAY_NAME),
            None => crate::DISPLAY_NAME.to_owned(),
        };
        ctx.send_viewport_cmd(ViewportCommand::Title(title));
    }

    pub fn open(&mut self, ctx: &Context, path: &Path) {
        let pdf = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"));
        let files = if pdf {
            OpenFiles {
                pdf: Some(absolute(path)),
                board: None,
                history_paths: vec![absolute(path)],
            }
        } else {
            OpenFiles {
                board: Some(absolute(path)),
                pdf: None,
                history_paths: vec![absolute(path)],
            }
        };
        self.request_open(ctx, files);
    }

    fn request_open(&mut self, ctx: &Context, files: OpenFiles) {
        if self.pending_open.is_some() || self.replace_prompt.is_some() {
            return;
        }
        let mut changes = Vec::new();
        if let Some(tab) = self.tabs.first() {
            for (kind, old, new) in [
                (
                    "BoardView",
                    tab.board().map(|b| b.path.as_path()),
                    files.board.as_deref(),
                ),
                ("Schematic", tab.viewer().path(), files.pdf.as_deref()),
            ] {
                if let (Some(old), Some(new)) = (old, new)
                    && old != new
                {
                    changes.push(format!("{kind}: {} → {}", file_name(old), file_name(new)));
                }
            }
        }
        if changes.is_empty() {
            self.begin_open(ctx, files);
        } else {
            self.replace_prompt = Some((files, changes.join("\n")));
            ctx.request_repaint();
        }
    }

    fn answer_replace(&mut self, ctx: &Context, accept: bool) {
        if let Some((files, _)) = self.replace_prompt.take()
            && accept
        {
            self.begin_open(ctx, files);
        }
    }

    fn focus_session(&mut self, ctx: &Context, front: ViewMode) {
        let Some(tab) = self.tabs.first_mut() else {
            return;
        };
        self.current = 1;
        if let Some(board) = tab.board_mut() {
            match front {
                ViewMode::Board => board.show_board(&mut self.status),
                ViewMode::Schematic => board.show_schematic(ctx, &mut self.status),
            }
        } else {
            self.status.info = format!(
                "Loaded schematic: {} ({} pages).",
                tab.name(),
                tab.viewer().page_count()
            );
        }
        let name = tab.name();
        self.set_title(ctx, Some(&name));
        ctx.request_repaint();
    }

    fn begin_open(&mut self, ctx: &Context, files: OpenFiles) {
        let front = if files.board.is_some() {
            ViewMode::Board
        } else {
            ViewMode::Schematic
        };
        let old = self.tabs.first();
        let board = files.board.filter(|p| {
            old.and_then(DocumentTab::board)
                .is_none_or(|b| &b.path != p)
        });
        let pdf = files
            .pdf
            .filter(|p| old.and_then(|t| t.viewer().path()) != Some(p.as_path()));
        let Some(label) = board.as_deref().or(pdf.as_deref()).map(file_name) else {
            for path in files.history_paths {
                self.add_recent(&path);
            }
            self.focus_session(ctx, front);
            return;
        };
        let board_path = board.clone();
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        // Prepare all changed slots before swapping either; a failed pair leaves
        // both original documents and their selection/reader state untouched.
        match std::thread::Builder::new()
            .name("session-open".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(|| {
                    let doc = board
                        .as_deref()
                        .map(|p| {
                            Document::open(p).map_err(|e| {
                                format!("Could not open BoardView {}: {e}", p.display())
                            })
                        })
                        .transpose()?;
                    let diagram = pdf
                        .as_deref()
                        .map(|p| {
                            SchematicDocument::open(p).map_err(|e| {
                                format!("Could not open schematic {}: {e}", p.display())
                            })
                        })
                        .transpose()?;
                    Ok((doc, diagram))
                })
                .unwrap_or_else(|_| Err("The document reader stopped unexpectedly.".into()));
                let _ = tx.send(result);
                wake.request_repaint();
            }) {
            Ok(_) => {
                self.status.info = format!("Opening {label}...");
                self.pending_open = Some(PendingOpen {
                    label,
                    front,
                    result: rx,
                    board_path,
                    history_paths: files.history_paths,
                });
                self.loading_started = Instant::now();
                self.last_error = None;
            }
            Err(e) => self.open_error(format!("Could not start file reader: {e}")),
        }
        ctx.request_repaint();
    }

    fn open_error(&mut self, error: String) {
        self.error = Some(error.clone());
        self.last_error = Some(error);
        self.status.info = "File could not be opened.".into();
    }

    fn finish_open(&mut self, ctx: &Context) {
        let Some(job) = &self.pending_open else {
            return;
        };
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("File reader disconnected.".into()),
        };
        let job = self.pending_open.take().unwrap();
        let (board, pdf) = match result {
            Ok(pair) => pair,
            Err(e) => {
                self.open_error(e);
                return;
            }
        };
        if let (Some(path), Some(doc)) = (job.board_path, board) {
            let mut canvas = BoardCanvas::new();
            canvas.set_wire_layer_filter(self.toolbar.tview_on, self.toolbar.bview_on);
            canvas.show_outline = self.view_outline;
            canvas.show_pins = self.view_pins;
            canvas.show_test_points = self.view_test_points;
            let mut next = BoardTab::new(self.next_uid, path.clone(), doc, canvas);
            if let Some(doc) = pdf {
                next.schematic = SchematicViewer::from_document(doc, false);
            } else if let Some(mut old) = self.tabs.pop() {
                next.schematic = std::mem::take(old.viewer_mut());
                next.schematic.attach_to_board();
            }
            self.tabs.clear();
            self.tabs.push(next.into());
            self.next_uid += 1;
            self.toolbar.clear_selection();
            self.status.layer = "Side: TOP".into();
            self.status.zoom = "Zoom: 100%".into();
        } else if let Some(pdf) = pdf {
            let path = pdf.path.clone();
            if let Some(board) = self.tabs.first_mut().and_then(DocumentTab::board_mut) {
                board.schematic = SchematicViewer::from_document(pdf, false);
            } else {
                self.tabs.clear();
                self.tabs.push(DocumentTab::Pdf {
                    uid: self.next_uid,
                    path: path.clone(),
                    viewer: SchematicViewer::from_document(pdf, true),
                });
                self.next_uid += 1;
            }
        }
        for path in job.history_paths {
            self.add_recent(&path);
        }
        self.live_document_changed();
        self.focus_session(ctx, job.front);
    }

    fn home_action(&mut self, ctx: &Context, action: HomeAction) {
        match action {
            HomeAction::Browse => self.browse(ctx),
            HomeAction::OpenLocal(path) => {
                if path.is_file() {
                    self.open(ctx, &path);
                } else {
                    self.recents.retain(|p| Path::new(p) != path);
                    self.save_recents();
                    self.open_error(format!("File no longer available at {}. Removed from history. Use Open File to locate it again.", path.display()));
                }
            }
            HomeAction::OpenModel {
                title,
                board: None,
                pdf: None,
            } => self.open_error(format!(
                "The files of \"{title}\" are missing; download the model again."
            )),
            HomeAction::OpenModel { board, pdf, .. } => self.request_open(
                ctx,
                OpenFiles {
                    board: board.as_deref().map(absolute),
                    pdf: pdf.as_deref().map(absolute),
                    history_paths: Vec::new(),
                },
            ),
        }
    }

    fn open_selection(&mut self, ctx: &Context, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let mut files = OpenFiles::default();
        for path in paths {
            let path = absolute(&path);
            let extension = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or_default();
            let slot = if extension.eq_ignore_ascii_case("pdf") {
                &mut files.pdf
            } else if OPEN_FILTER
                .iter()
                .any(|ext| extension.eq_ignore_ascii_case(ext))
            {
                &mut files.board
            } else {
                self.open_error(format!(
                    "Unsupported file: {}. Select a BoardView or a schematic PDF.",
                    file_name(&path)
                ));
                return;
            };
            if slot.is_some() {
                self.open_error(
                    "Choose at most one BoardView and one schematic PDF at a time.".into(),
                );
                return;
            }
            *slot = Some(path.clone());
            files.history_paths.push(path);
        }
        self.request_open(ctx, files);
    }

    fn browse(&mut self, ctx: &Context) {
        // Use one combined filter: a remembered Windows file-type choice must
        // never put this entry point back into board-only (or PDF-only) mode.
        let supported: Vec<_> = OPEN_FILTER.iter().copied().chain(["pdf"]).collect();
        let dialog = rfd::FileDialog::new()
            .set_title("Open BoardView + PDF  |  Ctrl+click to select both")
            .add_filter("BoardView + PDF", &supported);
        if let Some(paths) = dialog.pick_files() {
            self.open_selection(ctx, paths);
        }
    }

    fn close_tab(&mut self, ctx: &Context, index: usize) {
        if index == 0 || index > self.tabs.len() {
            return;
        }
        self.tabs.remove(index - 1);
        self.live_document_changed();
        if self.current >= index && self.current > 0 {
            self.current = (self.current - 1)
                .max(if self.tabs.is_empty() { 0 } else { 1 })
                .min(self.tabs.len());
        }
        if self.tabs.is_empty() {
            self.current = 0;
            self.toolbar.clear_selection();
            self.set_title(ctx, None);
            self.status.info = "Ready".into();
        }
    }

    pub fn tick(&mut self, ctx: &Context) {
        self.updates.tick(ctx);
        self.home.poll(ctx);
        self.apply_mouse_settings();
        self.collect_toasts();
        let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        if let Some(path) = dropped {
            self.open(ctx, &path);
        }
        let mut status = std::mem::replace(
            &mut self.status,
            Status {
                info: String::new(),
                layer: String::new(),
                zoom: String::new(),
            },
        );
        let mut close = Vec::new();
        let mut open = None;
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            tab.viewer_mut().tick(ctx);
            if let Some(path) = tab.viewer_mut().take_open_request() {
                open = Some(path);
            }
            match tab {
                DocumentTab::Board(board) => board.handle_schematic_events(&mut status),
                DocumentTab::Pdf { viewer, .. } => {
                    for event in viewer.take_events() {
                        match event {
                            SchematicEvent::CloseRequested => close.push(index + 1),
                            _ => {}
                        }
                    }
                }
            }
        }
        self.status = status;
        close.dedup();
        for index in close.into_iter().rev() {
            self.close_tab(ctx, index);
        }
        if let Some(path) = open {
            self.open(ctx, &path);
        }
        self.run_board_request(ctx);
        self.finish_open(ctx);
        self.poll_live_demo(ctx);
    }

    /// Put the schematic's text into the Parts / Nets box and search it, like
    /// typing it there and pressing Enter.
    fn run_board_request(&mut self, ctx: &Context) {
        let mut status = std::mem::replace(
            &mut self.status,
            Status {
                info: String::new(),
                layer: String::new(),
                zoom: String::new(),
            },
        );
        if let Some(index) = self.current.checked_sub(1)
            && let Some(tab) = self.tabs.get_mut(index).and_then(DocumentTab::board_mut)
        {
            tab.apply_board_reset(&mut self.toolbar, &mut status);
        }
        self.status = status;
        let Some(tab) = self.tab() else {
            return;
        };
        let Some(request) = tab.board_request.take() else {
            return;
        };
        let board = &tab.doc.board;
        let (wanted, found, kind) = match &request {
            BoardRequest::Part(name) => (name, resolve_name(board.parts.keys(), name), "Part"),
            BoardRequest::Net(name) => (name, resolve_name(board.nets.keys(), name), "Net"),
        };
        let text = found.clone().unwrap_or_else(|| wanted.clone());
        match request {
            BoardRequest::Part(_) => self.toolbar.parts.text = text,
            BoardRequest::Net(_) => self.toolbar.nets.text = text,
        }
        match found {
            Some(name) => {
                let action = match request {
                    BoardRequest::Part(_) => ToolbarAction::PartSearched(name.clone()),
                    BoardRequest::Net(_) => ToolbarAction::NetSearched(name.clone()),
                };
                self.apply_toolbar(ctx, action);
                if matches!(request, BoardRequest::Part(_)) {
                    // Close up on the part, like "Find in Schematic" does in the PDF.
                    self.with_tab(|t| t.canvas.focus_part(&t.doc, &name));
                }
                self.status.info = format!("📄 → 🖥  {kind} \"{name}\" found on the board.");
            }
            None => {
                self.status.info = format!("{kind} \"{wanted}\" was not found on this board.");
            }
        }
    }

    fn tab(&mut self) -> Option<&mut BoardTab> {
        self.current
            .checked_sub(1)
            .and_then(|i| self.tabs.get_mut(i))
            .and_then(DocumentTab::board_mut)
    }

    fn active_viewer(&mut self) -> Option<&mut SchematicViewer> {
        self.current
            .checked_sub(1)
            .and_then(|i| self.tabs.get_mut(i))
            .map(DocumentTab::viewer_mut)
    }

    fn with_tab(&mut self, action: impl FnOnce(&mut BoardTab)) {
        let mut status = std::mem::replace(
            &mut self.status,
            Status {
                info: String::new(),
                layer: String::new(),
                zoom: String::new(),
            },
        );
        if let Some(tab) = self
            .current
            .checked_sub(1)
            .and_then(|i| self.tabs.get_mut(i))
            .and_then(DocumentTab::board_mut)
        {
            action(tab);
            tab.handle_canvas_events(&mut self.toolbar, &mut status);
        }
        self.status = status;
    }

    fn apply_toolbar(&mut self, ctx: &Context, action: ToolbarAction) {
        match action {
            ToolbarAction::Open => self.browse(ctx),
            ToolbarAction::RotateCcw => self.with_tab(|t| t.canvas.rotate_ccw()),
            ToolbarAction::RotateCw => self.with_tab(|t| t.canvas.rotate_cw()),
            ToolbarAction::ZoomOut => self.with_tab(|t| t.canvas.zoom_out(&t.doc)),
            ToolbarAction::ZoomFit => self.with_tab(|t| t.canvas.zoom_to_fit(&t.doc)),
            ToolbarAction::ZoomIn => self.with_tab(|t| t.canvas.zoom_in(&t.doc)),
            ToolbarAction::WireFilter(top, bottom) => {
                self.with_tab(|t| t.canvas.set_wire_layer_filter(top, bottom))
            }
            ToolbarAction::Layer(layer) => self.with_tab(|t| t.canvas.set_layer(layer)),
            ToolbarAction::FlipHorizontal => self.with_tab(|t| t.canvas.flip_horizontal()),
            ToolbarAction::FlipVertical => self.with_tab(|t| t.canvas.flip_vertical()),
            ToolbarAction::PinPicked(id) => self.with_tab(|t| {
                if let Some(pin) = t.doc.board.pins.get(id)
                    && Some(pin.part_name.as_str()) == t.canvas.selected_part.as_deref()
                {
                    t.canvas.select_pin(&t.doc, id, false);
                }
            }),
            ToolbarAction::PartSearched(name) => {
                let mut status = std::mem::replace(
                    &mut self.status,
                    Status {
                        info: String::new(),
                        layer: String::new(),
                        zoom: String::new(),
                    },
                );
                if let Some(tab) = self
                    .current
                    .checked_sub(1)
                    .and_then(|i| self.tabs.get_mut(i))
                    .and_then(DocumentTab::board_mut)
                {
                    tab.canvas.select_part_by_name(&tab.doc, &name, true);
                    tab.handle_canvas_events(&mut self.toolbar, &mut status);
                    if tab.doc.board.parts.contains_key(&name) {
                        tab.side.show_part_pins(&tab.doc, Some(&name), None);
                    }
                }
                self.status = status;
            }
            ToolbarAction::NetSearched(net) => {
                let mut status = std::mem::replace(
                    &mut self.status,
                    Status {
                        info: String::new(),
                        layer: String::new(),
                        zoom: String::new(),
                    },
                );
                if let Some(tab) = self
                    .current
                    .checked_sub(1)
                    .and_then(|i| self.tabs.get_mut(i))
                    .and_then(DocumentTab::board_mut)
                {
                    tab.canvas.select_net_by_name(&tab.doc, &net, true);
                    tab.handle_canvas_events(&mut self.toolbar, &mut status);
                    tab.side.show_net_pins(&tab.doc, &net);
                }
                self.status = status;
            }
        }
    }

    /// Automated visual checks (`--snapshot` only): `part:U1`, `net:GND`, `wire`, `zoom:N`, `bottom`, `rotate`, `tp`, `parttext:…`, `nettext:…`.
    pub fn qa_action(&mut self, ctx: &Context, action: &str) {
        let (name, value) = action.split_once(':').unwrap_or((action, ""));
        match name {
            "update-progress-preview" => self.updates.preview_transfer(),
            "pinlist" => self.toolbar.show_pin_list(),
            "pin" => self.with_tab(|t| {
                if let Some(id) = t
                    .canvas
                    .selected_part
                    .as_ref()
                    .and_then(|name| t.doc.board.parts.get(name))
                    .and_then(|p| {
                        p.pins
                            .iter()
                            .copied()
                            .find(|&id| t.doc.board.pins[id].pin_number == value)
                    })
                {
                    t.canvas.select_pin(&t.doc, id, false);
                }
            }),
            "part" => self.apply_toolbar(ctx, ToolbarAction::PartSearched(value.into())),
            "net" => self.apply_toolbar(ctx, ToolbarAction::NetSearched(value.into())),
            "wire" => self.with_tab(|t| {
                if let Some(part) = t.canvas.selected_part.clone() {
                    t.canvas.show_wiring_for_part(&t.doc, &part);
                }
            }),
            "zoom" => {
                for _ in 0..value.parse::<usize>().unwrap_or(1) {
                    self.with_tab(|t| t.canvas.zoom_in(&t.doc));
                }
            }
            "bottom" => self.with_tab(|t| t.canvas.set_layer(Layer::Bottom)),
            "rotate" => self.with_tab(|t| t.canvas.rotate_cw()),
            "tp" => self.with_tab(|t| t.canvas.show_test_points = true),
            "parttext" => self.toolbar.parts.text = value.into(),
            "libdownload" => {
                if let Some(model) = self.home.find_model(value) {
                    self.home.download(ctx, &model);
                }
            }
            "libopen" => {
                if let Some(action) = self.home.qa_open(value) {
                    self.home_action(ctx, action);
                }
            }
            "home" => self.current = 0,
            "offline" => {
                self.current = 0;
                self.home.show_local = true;
            }
            "options" => {
                self.options.mouse = self.mouse;
                self.options.set_tab(value.parse().unwrap_or(0));
                self.dialog = Some(Dialog::Options);
            }
            "view" => {
                let mut status = std::mem::replace(
                    &mut self.status,
                    Status {
                        info: String::new(),
                        layer: String::new(),
                        zoom: String::new(),
                    },
                );
                if let Some(index) = self.current.checked_sub(1)
                    && let Some(tab) = self.tabs.get_mut(index).and_then(DocumentTab::board_mut)
                {
                    if value == "board" {
                        tab.show_board(&mut status);
                        tab.apply_board_reset(&mut self.toolbar, &mut status);
                    } else {
                        tab.show_schematic(ctx, &mut status);
                    }
                }
                self.status = status;
            }
            "findschematic" => {
                let mut status = std::mem::replace(
                    &mut self.status,
                    Status {
                        info: String::new(),
                        layer: String::new(),
                        zoom: String::new(),
                    },
                );
                if let Some(tab) = self.tab() {
                    tab.find_in_schematic(value, &mut status);
                }
                self.status = status;
            }
            "findpart" | "findnet" => {
                if let Some(tab) = self.tab() {
                    let name = value.to_owned();
                    tab.board_request = Some(if action.starts_with("findpart") {
                        BoardRequest::Part(name)
                    } else {
                        BoardRequest::Net(name)
                    });
                    tab.enter_board();
                }
                self.run_board_request(ctx);
            }
            "nettext" => self.toolbar.nets.text = value.into(),
            "pdf" => self.open(ctx, Path::new(value)),
            "pdfpage" => {
                if let Some(viewer) = self.active_viewer() {
                    for _ in 1..value.parse::<usize>().unwrap_or(1) {
                        viewer.next_page();
                    }
                }
            }
            "pdfsearch" => {
                if let Some(viewer) = self.active_viewer() {
                    viewer.set_query(value.to_owned());
                }
            }
            "pdfnext" => {
                if let Some(viewer) = self.active_viewer() {
                    viewer.search_step(true);
                }
            }
            "pdfword" => {
                if let Some(viewer) = self.active_viewer() {
                    viewer.qa_select_match_word();
                }
            }
            "pdftool" => {
                let tool = match value {
                    "select" => crate::ui::schematic::Tool::Select,
                    "marker" => crate::ui::schematic::Tool::Marker,
                    _ => crate::ui::schematic::Tool::Hand,
                };
                if let Some(viewer) = self.active_viewer() {
                    viewer.set_tool(tool);
                }
            }
            "pdfstroke" => {
                let coords: Vec<f32> = value.split(',').filter_map(|v| v.parse().ok()).collect();
                if let Some(viewer) = self.active_viewer() {
                    let pen = coords.first().copied().unwrap_or(0.0) as usize;
                    let points = coords[1.min(coords.len())..].as_chunks::<2>().0.to_vec();
                    viewer.qa_stroke(pen, points);
                }
            }
            "pdfwheel" => {
                let notches: f32 = value.parse().unwrap_or(1.0);
                if let Some(viewer) = self.active_viewer() {
                    viewer.qa_wheel(notches);
                }
            }
            "pdfzoom" => {
                if let Some(viewer) = self.active_viewer() {
                    for _ in 0..value.parse::<usize>().unwrap_or(1) {
                        viewer.zoom_in();
                    }
                }
            }
            _ => {}
        }
    }

    fn shortcuts(&mut self, ctx: &Context) {
        if self.updates.is_open() {
            return;
        }
        if self.pending_open.is_some() || self.replace_prompt.is_some() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::O)) {
            self.browse(ctx);
        }
        if self.dialog.is_some() || self.error.is_some() || egui::Popup::is_any_open(ctx) {
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            // In the schematic, Escape first clears the text selection or search.
            let cleared =
                self.schematic_shown() && self.active_viewer().is_some_and(|v| v.escape());
            if !cleared {
                let index = self.current;
                self.close_tab(ctx, index);
            }
            return;
        }
        let schematic_shown = self.schematic_shown();
        if self.current == 0 || schematic_shown || ctx.egui_wants_keyboard_input() {
            return;
        }
        let keys = ctx.input(|i| {
            if i.modifiers.ctrl || i.modifiers.alt || i.modifiers.command {
                return Vec::new();
            }
            [
                Key::Space,
                Key::H,
                Key::V,
                Key::R,
                Key::Period,
                Key::Comma,
                Key::F,
                Key::Plus,
                Key::Equals,
                Key::Minus,
            ]
            .into_iter()
            .filter(|&k| i.key_pressed(k))
            .collect::<Vec<_>>()
        });
        for key in keys {
            self.with_tab(|t| match key {
                Key::Space => t.canvas.flip_layer(),
                Key::H => t.canvas.flip_horizontal(),
                Key::V => t.canvas.flip_vertical(),
                Key::R | Key::Period => t.canvas.rotate_cw(),
                Key::Comma => t.canvas.rotate_ccw(),
                Key::F => t.canvas.zoom_to_fit(&t.doc),
                Key::Plus | Key::Equals => t.canvas.zoom_in(&t.doc),
                Key::Minus => t.canvas.zoom_out(&t.doc),
                _ => {}
            });
        }
    }

    /// The current board tab is showing its schematic (PDF) rather than the board.
    fn schematic_shown(&self) -> bool {
        self.current
            .checked_sub(1)
            .and_then(|i| self.tabs.get(i))
            .is_some_and(DocumentTab::shows_pdf)
    }

    /// View menu while the schematic is in front: PDF commands only.
    fn schematic_view_menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(230.0);
        let Some(viewer) = self.active_viewer() else {
            return;
        };
        let has_pdf = viewer.has_document();
        let item = |ui: &mut Ui, label: &str, shortcut: &str| {
            ui.add_enabled(has_pdf, egui::Button::new(label).shortcut_text(shortcut))
                .clicked()
        };
        if item(ui, "Zoom In", "Ctrl+Wheel up") {
            viewer.zoom_in();
        }
        if item(ui, "Zoom Out", "Ctrl+Wheel down") {
            viewer.zoom_out();
        }
        if item(ui, "Fit Width", "") {
            viewer.fit_width_to_view();
        }
        if item(ui, "Actual Size (100%)", "") {
            viewer.reset_zoom();
        }
        ui.separator();
        if item(ui, "Next Page", "PageDown") {
            viewer.next_page();
        }
        if item(ui, "Previous Page", "PageUp") {
            viewer.prev_page();
        }
        ui.separator();
        if item(ui, "Search in PDF...", "Ctrl+F") {
            viewer.focus_search();
        }
    }

    fn menu_bar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let rect = ui.max_rect();
        ui.painter().line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            Stroke::new(1.0, BORDER),
        );
        let schematic_shown = self.schematic_shown();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.style_mut().override_font_id = Some(regular(12.0));
            ui.menu_button("File", |ui| {
                ui.set_min_width(200.0);
                if ui
                    .add(egui::Button::new("Open...").shortcut_text("Ctrl+O"))
                    .clicked()
                {
                    self.browse(&ctx);
                }
                let recents: Vec<String> = self.recents.iter().take(20).cloned().collect();
                ui.add_enabled_ui(!recents.is_empty(), |ui| {
                    ui.menu_button("Recent Files", |ui| {
                        for path in &recents {
                            let label = Path::new(path)
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            if ui.button(label).on_hover_text(path).clicked() {
                                self.open(&ctx, Path::new(path));
                            }
                        }
                    });
                });
                if ui
                    .add(egui::Button::new("Close Tab").shortcut_text("Esc"))
                    .clicked()
                {
                    let index = self.current;
                    self.close_tab(&ctx, index);
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("Exit").shortcut_text("Alt+F4"))
                    .clicked()
                {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            });
            ui.menu_button("View", |ui| {
                if schematic_shown {
                    self.schematic_view_menu(ui);
                    return;
                }
                ui.set_min_width(230.0);
                if ui
                    .checkbox(&mut self.view_outline, "Board Outline")
                    .changed()
                {
                    let value = self.view_outline;
                    self.with_tab(|t| t.canvas.show_outline = value);
                }
                if ui.checkbox(&mut self.view_pins, "Pins").changed() {
                    let value = self.view_pins;
                    self.with_tab(|t| t.canvas.show_pins = value);
                }
                if ui
                    .checkbox(&mut self.view_test_points, "Test Nails / Vias")
                    .changed()
                {
                    let value = self.view_test_points;
                    self.with_tab(|t| t.canvas.show_test_points = value);
                }
                ui.separator();
                if ui.button("Flip the Board (Space)").clicked() {
                    self.with_tab(|t| t.canvas.flip_layer());
                }
                if ui.button("Flip Board Horizontally (H)").clicked() {
                    self.with_tab(|t| t.canvas.flip_horizontal());
                }
                if ui.button("Flip Board Vertically (V)").clicked() {
                    self.with_tab(|t| t.canvas.flip_vertical());
                }
                ui.separator();
                if ui.button("Rotate Clockwise (R)").clicked() {
                    self.with_tab(|t| t.canvas.rotate_cw());
                }
                if ui.button("Rotate Anticlockwise (,)").clicked() {
                    self.with_tab(|t| t.canvas.rotate_ccw());
                }
            });
            ui.menu_button("Options", |ui| {
                if ui.button("Settings...").clicked() {
                    self.options.mouse = self.mouse;
                    self.options.saved = false;
                    self.dialog = Some(Dialog::Options);
                }
            });
            ui.menu_button("Help", |ui| {
                ui.set_min_width(230.0);
                if ui.button("Controls (Keyboard & Mouse)").clicked() {
                    self.dialog = Some(Dialog::Controls);
                    self.controls_tab = 0;
                }
                ui.separator();
                if ui.button("About BoardViewer").clicked() {
                    self.dialog = Some(Dialog::About);
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.updates.button(ui);
                if let Some(demo) = &mut self.live_demo {
                    demo.toggle(ui);
                }
            });
        });
    }

    /// Right side of the status bar: the board's side and zoom, or the PDF's
    /// page and zoom while the schematic is in front.
    fn status_sides(&self) -> (String, String) {
        let pdf = self
            .current
            .checked_sub(1)
            .and_then(|i| self.tabs.get(i))
            .filter(|t| t.shows_pdf())
            .map(DocumentTab::viewer);
        match pdf {
            Some(viewer) if viewer.has_document() => (
                format!(
                    "Page {} / {}",
                    viewer.current_page() + 1,
                    viewer.page_count()
                ),
                format!("Zoom: {}%", viewer.zoom_percent()),
            ),
            Some(_) => ("Schematic".to_owned(), String::new()),
            None => (self.status.layer.clone(), self.status.zoom.clone()),
        }
    }

    fn status_bar(&self, ui: &mut Ui) {
        let rect = ui.max_rect();
        ui.painter().line_segment(
            [rect.left_top(), rect.right_top()],
            Stroke::new(1.0, hex(0x283038)),
        );
        ui.horizontal_centered(|ui| {
            ui.add_space(6.0);
            let info_width = (ui.available_width() - 230.0).max(80.0);
            ui.scope(|ui| {
                ui.set_max_width(info_width);
                ui.add(
                    egui::Label::new(egui::RichText::new(&self.status.info).color(theme::TEXT))
                        .truncate(),
                );
            });
            let (left, right) = self.status_sides();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(10.0);
                ui.label(egui::RichText::new(&right).font(semibold(12.0)).color(CYAN));
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);
                ui.label(egui::RichText::new(&left).font(bold(12.0)).color(NEON))
                    .on_hover_text(&self.backend);
                ui.add_space(4.0);
                ui.separator();
            });
        });
    }

    fn tab_bar(&mut self, ui: &mut Ui) -> Option<usize> {
        let mut close = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let names: Vec<String> = std::iter::once("Main".to_owned())
                .chain(self.tabs.iter().map(DocumentTab::name))
                .collect();
            for (index, name) in names.iter().enumerate() {
                let selected = self.current == index;
                let font = if selected { bold(12.0) } else { semibold(12.0) };
                let text_width = ui
                    .painter()
                    .layout_no_wrap(name.clone(), font.clone(), Color32::WHITE)
                    .size()
                    .x
                    .min(220.0);
                let closable = index > 0;
                let width = text_width + 32.0 + if closable { 20.0 } else { 0.0 };
                let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
                let fill = if selected {
                    hex(0x283037)
                } else if response.hovered() {
                    hex(0x232930)
                } else {
                    hex(0x1e2328)
                };
                let color = if selected {
                    NEON
                } else if response.hovered() {
                    hex(0xcbd5e1)
                } else {
                    MUTED
                };
                let painter = ui.painter();
                painter.rect(
                    rect,
                    egui::CornerRadius {
                        nw: 6,
                        ne: 6,
                        sw: 0,
                        se: 0,
                    },
                    fill,
                    Stroke::new(1.0, BORDER),
                    StrokeKind::Inside,
                );
                if selected {
                    painter.line_segment(
                        [
                            rect.left_bottom() + vec2(1.0, -1.0),
                            rect.right_bottom() + vec2(-1.0, -1.0),
                        ],
                        Stroke::new(2.0, NEON),
                    );
                }
                let text_rect = egui::Rect::from_min_size(
                    rect.min + vec2(16.0, 0.0),
                    vec2(text_width, rect.height()),
                );
                painter.with_clip_rect(text_rect).text(
                    text_rect.left_center(),
                    Align2::LEFT_CENTER,
                    name,
                    font,
                    color,
                );
                if closable {
                    let x_rect = egui::Rect::from_center_size(
                        egui::pos2(rect.max.x - 16.0, rect.center().y),
                        vec2(16.0, 16.0),
                    );
                    let x_response =
                        ui.interact(x_rect, Id::new(("close-tab", index)), Sense::click());
                    if x_response.hovered() {
                        ui.painter().rect_filled(x_rect, 3.0, hex(0x3a4450));
                    }
                    let c = x_rect.center();
                    let stroke = Stroke::new(1.4, if x_response.hovered() { NEON } else { MUTED });
                    ui.painter()
                        .line_segment([c + vec2(-3.5, -3.5), c + vec2(3.5, 3.5)], stroke);
                    ui.painter()
                        .line_segment([c + vec2(3.5, -3.5), c + vec2(-3.5, 3.5)], stroke);
                    if x_response.clicked() {
                        close = Some(index);
                        continue;
                    }
                }
                if response.clicked() {
                    self.current = index;
                }
            }
        });
        close
    }

    /// The BoardView | Schematic switcher; returns the mode the user picked.
    fn board_bottom_bar(ui: &mut Ui, mode: ViewMode) -> Option<ViewMode> {
        let mut picked = None;
        // Two equal buttons in the middle of the bar.
        const BUTTON_WIDTH: f32 = 340.0;
        const GAP: f32 = 8.0;
        ui.horizontal_centered(|ui| {
            // Narrow windows: shrink the buttons so both always fit.
            let width = BUTTON_WIDTH
                .min((ui.available_width() - GAP - 12.0) / 2.0)
                .max(90.0);
            let total = 2.0 * width + GAP;
            ui.add_space(((ui.available_width() - total) / 2.0).max(6.0));
            ui.spacing_mut().item_spacing.x = GAP;
            for (target, label, tip) in [
                (
                    ViewMode::Board,
                    "🖥  BoardView",
                    "Show BoardView layout (Canvas & Parts List)",
                ),
                (
                    ViewMode::Schematic,
                    "📄  Schematic",
                    "Show Schematic PDF Reader",
                ),
            ] {
                let font = bold(12.5);
                let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
                let active = mode == target;
                let hovered = response.hovered() && !active;
                let (fill, border, text) = if active {
                    (NEON, NEON, Color32::BLACK)
                } else if hovered {
                    (hex(0x17242c), NEON, NEON)
                } else {
                    (hex(0x12181d), hex(0x1f3440), CYAN)
                };
                ui.painter().rect(
                    rect,
                    4.0,
                    fill,
                    Stroke::new(1.0, border),
                    StrokeKind::Inside,
                );
                ui.painter()
                    .text(rect.center(), Align2::CENTER_CENTER, label, font, text);
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if response.on_hover_text(tip).clicked() {
                    picked = Some(target);
                }
            }
        });
        picked
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.shortcuts(&ctx);

        let menubar_frame = Frame::NONE.fill(WINDOW).inner_margin(Margin {
            left: 6,
            right: 6,
            top: 3,
            bottom: 3,
        });
        Panel::top("menubar")
            .frame(menubar_frame)
            .show(ui, |ui| self.menu_bar(ui));

        let schematic_was_shown = self.schematic_shown();
        let active = self.current > 0;
        let layer = self.tab().map_or(Layer::Top, |t| t.canvas.current_layer);
        let zoom_percent = self
            .current
            .checked_sub(1)
            .and_then(|i| self.tabs.get(i))
            .and_then(DocumentTab::board)
            .map(|t| t.canvas.zoom_percent(&t.doc));
        let (parts, nets) = match self
            .current
            .checked_sub(1)
            .and_then(|i| self.tabs.get(i))
            .and_then(DocumentTab::board)
        {
            Some(tab) => (tab.doc.part_names.clone(), tab.doc.net_names.clone()),
            None => (Vec::new(), Vec::new()),
        };
        let mut toolbar_actions = Vec::new();
        // The board toolbar only belongs to the board; the PDF has its own header.
        if !self.schematic_shown() {
            Panel::top("toolbar")
                .exact_size(Toolbar::height(ui.available_width()))
                .frame(Frame::NONE)
                .show(ui, |ui| {
                    toolbar_actions =
                        self.toolbar
                            .show(ui, active, layer, zoom_percent, &parts, &nets);
                });
        }
        for action in toolbar_actions {
            self.apply_toolbar(&ctx, action);
        }

        Panel::bottom("statusbar")
            .exact_size(24.0)
            .frame(Frame::NONE.fill(hex(0x14171a)))
            .show(ui, |ui| self.status_bar(ui));

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(WINDOW).inner_margin(Margin {
                left: 4,
                right: 4,
                top: 4,
                bottom: 4,
            }))
            .show(ui, |ui| {
                if let Some(index) = self.tab_bar(ui) {
                    self.close_tab(&ctx, index);
                }
                let pane = ui.available_rect_before_wrap();
                ui.painter().rect(
                    pane,
                    6.0,
                    WINDOW,
                    Stroke::new(1.0, BORDER),
                    StrokeKind::Inside,
                );
                let mut home_action = None;
                ui.scope_builder(egui::UiBuilder::new().max_rect(pane.shrink(1.0)), |ui| {
                    if self.current == 0 {
                        home_action = self.home.show(ui, self.watermark.as_ref(), &self.recents);
                        return;
                    }
                    if let Some(DocumentTab::Pdf { uid, viewer, .. }) =
                        self.tabs.get_mut(self.current - 1)
                    {
                        ui.push_id(("standalone-pdf", *uid), |ui| viewer.show(ui));
                        return;
                    }
                    let mut status = std::mem::replace(
                        &mut self.status,
                        Status {
                            info: String::new(),
                            layer: String::new(),
                            zoom: String::new(),
                        },
                    );
                    if let Some(tab) = self
                        .current
                        .checked_sub(1)
                        .and_then(|i| self.tabs.get_mut(i))
                        .and_then(DocumentTab::board_mut)
                    {
                        let uid = tab.uid;
                        Panel::bottom(Id::new(("board-bottom", uid)))
                            .exact_size(36.0)
                            .frame(Frame::NONE.fill(hex(0x0e1215)))
                            .show(ui, |ui| {
                                let rect = ui.max_rect();
                                ui.painter().line_segment(
                                    [rect.left_top(), rect.right_top()],
                                    Stroke::new(1.0, hex(0x1c252d)),
                                );
                                if let Some(mode) = Self::board_bottom_bar(ui, tab.mode) {
                                    match mode {
                                        ViewMode::Board => tab.show_board(&mut status),
                                        ViewMode::Schematic => {
                                            tab.show_schematic(ui.ctx(), &mut status)
                                        }
                                    }
                                }
                            });
                        tab.apply_board_reset(&mut self.toolbar, &mut status);
                        if tab.mode == ViewMode::Schematic {
                            egui::CentralPanel::default()
                                .frame(Frame::NONE.fill(WINDOW))
                                .show(ui, |ui| tab.schematic.show(ui));
                            tab.handle_schematic_events(&mut status);
                            if tab.board_request.is_some() {
                                ui.ctx().request_repaint();
                            }
                            self.status = status;
                            return;
                        }
                        Panel::right(Id::new(("side-panel", uid)))
                            .resizable(true)
                            .default_size(300.0)
                            .size_range(280.0..=420.0)
                            .frame(Frame::NONE.fill(WINDOW).inner_margin(4))
                            .show(ui, |ui| tab.side.show(ui, &tab.doc));
                        tab.canvas.schematic_loaded = tab.schematic.has_document();
                        egui::CentralPanel::default()
                            .frame(Frame::NONE.fill(Color32::BLACK))
                            .show(ui, |ui| {
                                tab.canvas.show(ui, &tab.doc);
                            });
                        tab.handle_canvas_events(&mut self.toolbar, &mut status);
                        tab.handle_panel_events(&mut self.toolbar, &mut status);
                    }
                    self.status = status;
                });
                if let Some(action) = home_action {
                    self.home_action(&ctx, action);
                }
            });

        if let Some(dialog) = self.dialog
            && !dialogs::show(
                &ctx,
                dialog,
                &mut self.options,
                &mut self.controls_tab,
                self.logo.as_ref(),
            )
        {
            self.dialog = None;
            if std::mem::take(&mut self.options.saved) {
                self.save_mouse_settings(self.options.mouse);
            }
        }
        if let Some(message) = self.error.clone()
            && !dialogs::error(&ctx, &message)
        {
            self.error = None;
        }
        if let Some((_, changes)) = &self.replace_prompt {
            let mut answer = None;
            let modal = egui::Modal::new(Id::new("replace-session-files")).show(&ctx, |ui| {
                ui.heading("Replace open file?");
                ui.label(changes);
                ui.label("Only the file(s) listed above will change in this session. No files on disk will be changed.");
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() { answer = Some(false); }
                    if ui.button("Replace").clicked() { answer = Some(true); }
                });
            });
            if let Some(accept) = answer.or_else(|| modal.should_close().then_some(false)) {
                self.answer_replace(&ctx, accept);
            }
        }
        if let Some(job) = &self.pending_open {
            overlay::show(&ctx, &job.label, self.loading_started);
        }
        self.collect_toasts();
        self.show_toast(&ctx);
        self.updates.dialog(&ctx);
        // Switching between board and PDF changes the toolbar; lay it out again
        // right away instead of waiting for the next mouse move.
        if self.schematic_shown() != schematic_was_shown {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &Context, app: &mut BoardViewerApp, width: f32) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(width, 720.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            app.tick(ui.ctx());
            app.show(ui);
        });
        output.textures_delta.clear();
        assert!(
            !ctx.tessellate(output.shapes, output.pixels_per_point)
                .is_empty()
        );
    }

    fn wait_for(app: &mut BoardViewerApp, ctx: &Context, ready: impl Fn(&BoardViewerApp) -> bool) {
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while !ready(app) {
            assert!(Instant::now() < deadline, "timeout: {}", app.status.info);
            frame(ctx, app, 1100.0);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn picker_routes_singles_and_pairs_and_rejects_conflicting_selections() {
        let ctx = Context::default();
        let board = absolute(Path::new("samples/test_sample.bdv"));
        let pdf = absolute(Path::new(
            "vendor/pdfcraft/crates/ui-egui/tests/data/form.pdf",
        ));
        for (paths, has_board, has_pdf) in [
            (vec![pdf.clone()], false, true),
            (vec![board.clone()], true, false),
            (vec![board.clone(), pdf.clone()], true, true),
            (vec![pdf.clone(), board.clone()], true, true),
        ] {
            let mut app = BoardViewerApp::new(&ctx, "TEST".into());
            app.recents.clear();
            let count = paths.len();
            app.open_selection(&ctx, paths);
            wait_for(&mut app, &ctx, |a| a.pending_open.is_none());
            assert_eq!(app.recents.len(), count);
            assert_eq!(app.tabs.len(), 1);
            assert_eq!(app.tabs[0].board().is_some(), has_board);
            assert_eq!(app.tabs[0].viewer().has_document(), has_pdf);
            assert_eq!(app.schematic_shown(), !has_board);
            for invalid in [
                vec![pdf.clone(), pdf.clone()],
                vec![board.clone(), board.clone()],
                vec![PathBuf::from("other.txt")],
            ] {
                app.open_selection(&ctx, invalid);
                assert!(app.error().is_some());
                assert!(app.pending_open.is_none() && app.replace_prompt.is_none());
                assert_eq!(app.recents.len(), count);
            }
        }
    }

    #[test]
    fn offline_history_tracks_only_successful_local_opens() {
        let ctx = Context::default();
        let mut app = BoardViewerApp::new(&ctx, "TEST".into());
        app.recents.clear();
        let pdf = absolute(Path::new(
            "vendor/pdfcraft/crates/ui-egui/tests/data/form.pdf",
        ));
        let board = absolute(Path::new("samples/test_sample.bdv"));
        app.home_action(
            &ctx,
            HomeAction::OpenModel {
                title: "Online".into(),
                board: Some(board.clone()),
                pdf: None,
            },
        );
        wait_for(&mut app, &ctx, |a| a.pending_open.is_none());
        assert!(app.recents.is_empty());
        app.open(&ctx, &pdf);
        wait_for(&mut app, &ctx, |a| a.pending_open.is_none());
        app.open(&ctx, &board);
        assert_eq!(app.recents.len(), 2);
        app.close_tab(&ctx, 1);
        app.home_action(&ctx, HomeAction::OpenLocal(pdf.clone()));
        wait_for(&mut app, &ctx, |a| a.pending_open.is_none());
        assert!(app.schematic_shown());
        assert_eq!(app.recents.len(), 2);
        assert_eq!(Path::new(&app.recents[0]), pdf);
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("gone.pdf");
        app.recents.push(missing.display().to_string());
        app.home_action(&ctx, HomeAction::OpenLocal(missing));
        assert_eq!(app.recents.len(), 2);
        assert!(app.error().unwrap().contains("no longer available"));
    }

    #[test]
    fn local_history_load_excludes_old_cache_paths_deleted_files_and_duplicates() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("cache");
        let local = temp.path().join("Local.pdf");
        let online = cache.join("models/id/Online.pdf");
        std::fs::create_dir_all(online.parent().unwrap()).unwrap();
        std::fs::write(&local, []).unwrap();
        std::fs::write(&online, []).unwrap();
        let json =
            serde_json::json!([online, local, local, temp.path().join("Gone.pdf")]).to_string();
        assert_eq!(
            local_history_from_json(&json, &cache),
            [local.to_string_lossy()]
        );
    }

    #[test]
    fn downloaded_models_open_with_or_without_a_board() {
        let ctx = Context::default();
        let mut app = BoardViewerApp::new(&ctx, "TEST".into());
        let pdf = absolute(Path::new(
            "vendor/pdfcraft/crates/ui-egui/tests/data/form.pdf",
        ));
        let board = absolute(Path::new("samples/test_sample.bdv"));
        let action = |board, pdf| HomeAction::OpenModel {
            title: "Test model".into(),
            board,
            pdf,
        };
        app.home_action(&ctx, action(None, Some(pdf.clone())));
        wait_for(&mut app, &ctx, |a| {
            a.tabs.first().is_some_and(|t| t.viewer().page_count() > 0)
        });
        assert!(app.schematic_shown());
        assert!(app.status_sides().0.starts_with("Page 1 /"));
        app.current = 0;
        app.home_action(&ctx, action(None, Some(pdf.clone())));
        assert_eq!((app.current, app.tabs.len()), (1, 1));
        app.tabs[0]
            .viewer_mut()
            .push_event_for_test(SchematicEvent::CloseRequested);
        frame(&ctx, &mut app, 1100.0);
        assert!(app.tabs.is_empty() && app.current == 0);
        for attach in [false, true] {
            app.home_action(
                &ctx,
                action(Some(board.clone()), attach.then(|| pdf.clone())),
            );
            wait_for(&mut app, &ctx, |a| {
                a.tabs
                    .first()
                    .is_some_and(|t| t.board().is_some() && t.viewer().has_document() == attach)
            });
            assert!(!app.schematic_shown());
            assert!(!app.tabs[0].board().unwrap().doc.board.parts.is_empty());
            app.close_tab(&ctx, 1);
        }
    }

    #[test]
    fn separately_downloaded_files_share_one_session_in_either_order() {
        let ctx = Context::default();
        let board = absolute(Path::new("samples/test_sample.bdv"));
        let pdf = absolute(Path::new(
            "vendor/pdfcraft/crates/ui-egui/tests/data/form.pdf",
        ));
        for pdf_first in [false, true] {
            let mut app = BoardViewerApp::new(&ctx, "TEST".into());
            for pick_pdf in [pdf_first, !pdf_first] {
                app.current = 0; // User returned to Main to click another result.
                app.home_action(
                    &ctx,
                    HomeAction::OpenModel {
                        title: "Library result".into(),
                        board: (!pick_pdf).then(|| board.clone()),
                        pdf: pick_pdf.then(|| pdf.clone()),
                    },
                );
                assert!(app.replace_prompt.is_none());
                wait_for(&mut app, &ctx, |a| a.pending_open.is_none());
                assert_eq!((app.current, app.tabs.len()), (1, 1));
                assert_eq!(app.schematic_shown(), pick_pdf);
            }
            let tab = app.tabs[0].board().unwrap();
            assert_eq!(tab.path, board);
            assert_eq!(tab.schematic.path(), Some(pdf.as_path()));
            app.qa_action(&ctx, "view:schematic");
            app.tabs[0]
                .viewer_mut()
                .push_event_for_test(SchematicEvent::FindPart("U1".into()));
            frame(&ctx, &mut app, 1100.0);
            assert_eq!(
                app.tabs[0].board().unwrap().canvas.selected_part.as_deref(),
                Some("U1")
            );
            app.qa_action(&ctx, "findschematic:U1");
            assert!(app.schematic_shown());
            assert_eq!(app.tabs[0].viewer().search_query(), "U1");
        }
    }

    #[test]
    fn replacing_slots_requires_consent_and_failed_pair_is_atomic() {
        let ctx = Context::default();
        let mut app = BoardViewerApp::new(&ctx, "TEST".into());
        let board = absolute(Path::new("samples/test_sample.bdv"));
        let pdf = absolute(Path::new(
            "vendor/pdfcraft/crates/ui-egui/tests/data/form.pdf",
        ));
        let scratch = tempfile::tempdir().unwrap();
        let board_b = scratch.path().join("second.bdv");
        let pdf_b = scratch.path().join("second.pdf");
        std::fs::copy(&board, &board_b).unwrap();
        std::fs::copy(&pdf, &pdf_b).unwrap();
        let pair = |board: &Path, pdf: &Path| OpenFiles {
            board: Some(board.to_owned()),
            pdf: Some(pdf.to_owned()),
            history_paths: Vec::new(),
        };
        let verify = |app: &BoardViewerApp, board: &Path, pdf: &Path| {
            assert_eq!(app.tabs.len(), 1);
            let tab = app.tabs[0].board().unwrap();
            assert_eq!(tab.path, board);
            assert_eq!(tab.schematic.path(), Some(pdf));
        };
        app.request_open(&ctx, pair(&board, &pdf));
        wait_for(&mut app, &ctx, |a| a.pending_open.is_none());
        for path in [&board_b, &pdf_b] {
            app.open(&ctx, path);
            assert!(app.replace_prompt.is_some() && app.pending_open.is_none());
            frame(&ctx, &mut app, 1100.0);
            app.answer_replace(&ctx, false);
            verify(&app, &board, &pdf);
        }
        app.open(&ctx, &pdf_b);
        app.answer_replace(&ctx, true);
        wait_for(&mut app, &ctx, |a| a.pending_open.is_none());
        verify(&app, &board, &pdf_b);
        app.open(&ctx, &board_b);
        app.answer_replace(&ctx, true);
        wait_for(&mut app, &ctx, |a| a.pending_open.is_none());
        verify(&app, &board_b, &pdf_b);
        app.open(&ctx, &board_b);
        assert!(app.replace_prompt.is_none() && app.pending_open.is_none());
        app.request_open(&ctx, pair(&board, &scratch.path().join("missing.pdf")));
        app.answer_replace(&ctx, true);
        wait_for(&mut app, &ctx, |a| a.pending_open.is_none());
        verify(&app, &board_b, &pdf_b);
        assert!(app.error().is_some());
    }

    #[test]
    fn missing_standalone_schematic_reports_an_error_and_returns_home() {
        let ctx = Context::default();
        let mut app = BoardViewerApp::new(&ctx, "TEST".into());
        app.home_action(
            &ctx,
            HomeAction::OpenModel {
                title: "Missing".into(),
                board: None,
                pdf: Some(PathBuf::from("samples/nonexistent-library-schematic.pdf")),
            },
        );
        wait_for(&mut app, &ctx, |a| a.error().is_some());
        assert!(
            app.error()
                .unwrap()
                .contains("nonexistent-library-schematic.pdf")
        );
        assert!(app.tabs.is_empty() && app.current == 0);
    }

    #[test]
    fn loads_a_board_into_a_tab_and_closes_it() {
        let ctx = Context::default();
        let mut app = BoardViewerApp::new(&ctx, "TEST".into());
        app.recents.clear();
        frame(&ctx, &mut app, 1100.0);
        let path = absolute(Path::new("samples/test_sample.bdv"));
        let doc = Document::open(&path).unwrap();
        app.tabs
            .push(BoardTab::new(99, path.clone(), doc, BoardCanvas::new()).into());
        app.current = 1;
        for width in [1100.0, 1400.0, 900.0] {
            frame(&ctx, &mut app, width);
        }
        assert!(app.status.zoom.starts_with("Zoom: "));
        app.apply_toolbar(&ctx, ToolbarAction::PartSearched("C1".into()));
        assert_eq!(
            app.tabs[0].board_mut().unwrap().canvas.current_layer,
            Layer::Bottom
        );
        assert_eq!(app.status.layer, "Side: BOTTOM");
        app.apply_toolbar(&ctx, ToolbarAction::NetSearched("GND".into()));
        assert_eq!(app.tabs[0].board_mut().unwrap().canvas.selected_net, "GND");
        frame(&ctx, &mut app, 1100.0);
        app.close_tab(&ctx, 1);
        assert!(app.tabs.is_empty() && app.current == 0 && app.status.info == "Ready");
    }

    #[test]
    fn board_selection_updates_toolbar_once_without_overwriting_user_typing() {
        let ctx = Context::default();
        let mut app = BoardViewerApp::new(&ctx, "TEST".into());
        let path = absolute(Path::new("samples/test_sample.bdv"));
        let doc = Document::open(&path).unwrap();
        let pin_two = doc.board.parts["U1"].pins[1];
        app.tabs
            .push(BoardTab::new(99, path, doc, BoardCanvas::new()).into());
        app.current = 1;
        app.with_tab(|t| t.canvas.select_part_by_name(&t.doc, "U1", false));
        assert_eq!(
            (&*app.toolbar.parts.text, &*app.toolbar.nets.text),
            ("U1", "VCC")
        );
        app.apply_toolbar(&ctx, ToolbarAction::PinPicked(pin_two));
        assert_eq!(
            app.tabs[0].board().unwrap().canvas.selected_pin,
            Some(pin_two)
        );
        assert_eq!(app.toolbar.nets.text, "GND");
        app.with_tab(|t| t.canvas.select_part_by_name(&t.doc, "R1", false));
        app.apply_toolbar(&ctx, ToolbarAction::PinPicked(pin_two)); // stale row after changing part
        assert_eq!(
            (&*app.toolbar.parts.text, &*app.toolbar.nets.text),
            ("R1", "VCC")
        );
        app.toolbar.nets.text = "user query".into();
        frame(&ctx, &mut app, 1100.0);
        assert_eq!(app.toolbar.nets.text, "user query");
        app.with_tab(|t| t.canvas.reset_selection());
        assert!(app.toolbar.parts.text.is_empty() && app.toolbar.nets.text.is_empty());
    }

    #[test]
    fn schematic_and_board_find_each_other() {
        let ctx = Context::default();
        let mut app = BoardViewerApp::new(&ctx, "TEST".into());
        app.recents.clear();
        let path = absolute(Path::new("samples/test_sample.bdv"));
        let doc = Document::open(&path).unwrap();
        app.tabs
            .push(BoardTab::new(98, path.clone(), doc, BoardCanvas::new()).into());
        app.current = 1;
        frame(&ctx, &mut app, 1100.0);

        // Schematic → board: "Find in Parts" fills the Parts box and selects the part
        // (case-insensitively, using the board's own spelling).
        app.tabs[0].board_mut().unwrap().board_request = Some(BoardRequest::Part("c1".into()));
        app.tabs[0].board_mut().unwrap().mode = ViewMode::Schematic;
        app.tabs[0].board_mut().unwrap().mode = ViewMode::Board;
        frame(&ctx, &mut app, 1100.0);
        assert!(app.tabs[0].board_mut().unwrap().board_request.is_none());
        assert_eq!(app.toolbar.parts.text, "C1");
        assert_eq!(
            app.tabs[0]
                .board_mut()
                .unwrap()
                .canvas
                .selected_part
                .as_deref(),
            Some("C1")
        );
        let tab = app.tabs[0].board().unwrap();
        assert!(
            tab.canvas.zoom_percent(&tab.doc) > 100.0,
            "Find in Parts zooms in on the part"
        );
        assert!(app.status.zoom.starts_with("Zoom: ") && app.status.zoom != "Zoom: 100%");
        assert!(
            app.status.info.contains("found on the board"),
            "{}",
            app.status.info
        );

        // "Find in Nets" fills the Nets box and highlights the net.
        app.tabs[0].board_mut().unwrap().board_request = Some(BoardRequest::Net("gnd".into()));
        frame(&ctx, &mut app, 1100.0);
        assert_eq!(app.toolbar.nets.text, "GND");
        assert_eq!(app.tabs[0].board_mut().unwrap().canvas.selected_net, "GND");

        // Unknown names are reported, not searched.
        app.tabs[0].board_mut().unwrap().board_request = Some(BoardRequest::Part("PQ9999".into()));
        frame(&ctx, &mut app, 1100.0);
        assert_eq!(app.toolbar.parts.text, "PQ9999");
        assert!(app.status.info.contains("not found"), "{}", app.status.info);

        // The schematic events route to the board and switch back to it.
        app.tabs[0].board_mut().unwrap().mode = ViewMode::Schematic;
        app.tabs[0]
            .board_mut()
            .unwrap()
            .schematic
            .push_event_for_test(SchematicEvent::FindPart("U1".into()));
        let mut status = Status {
            info: String::new(),
            layer: String::new(),
            zoom: String::new(),
        };
        app.tabs[0]
            .board_mut()
            .unwrap()
            .handle_schematic_events(&mut status);
        assert_eq!(app.tabs[0].board_mut().unwrap().mode, ViewMode::Board);
        assert_eq!(
            app.tabs[0].board_mut().unwrap().board_request,
            Some(BoardRequest::Part("U1".into()))
        );

        // Board → schematic without a PDF: a hint, and the board stays in front.
        app.tabs[0]
            .board_mut()
            .unwrap()
            .find_in_schematic("U1", &mut status);
        assert_eq!(app.tabs[0].board_mut().unwrap().mode, ViewMode::Board);
        assert!(status.info.contains("Open the schematic PDF"));
        assert!(!app.tabs[0].board_mut().unwrap().canvas.schematic_loaded);
    }

    #[test]
    fn mouse_options_reach_every_view() {
        let ctx = Context::default();
        let mut app = BoardViewerApp::new(&ctx, "TEST".into());
        app.recents.clear();
        let path = absolute(Path::new("samples/test_sample.bdv"));
        let doc = Document::open(&path).unwrap();
        app.tabs
            .push(BoardTab::new(95, path.clone(), doc, BoardCanvas::new()).into());
        app.current = 1;
        app.mouse = MouseSettings {
            scroll_speed: 2.0,
            drag_speed: 1.5,
            zoom_speed: 0.5,
            smooth_scroll: false,
        };
        frame(&ctx, &mut app, 1100.0);
        let tab = app.tabs[0].board().unwrap();
        assert_eq!(tab.canvas.drag_speed, 1.5);
        assert_eq!(tab.canvas.zoom_speed, 0.5);
        assert_eq!(tab.schematic.scroll_speed, 2.0);
        assert_eq!(tab.schematic.drag_speed, 1.5);
        assert!(!tab.schematic.smooth_scroll);
    }

    #[test]
    fn misses_show_a_short_not_found_message() {
        let ctx = Context::default();
        let mut app = BoardViewerApp::new(&ctx, "TEST".into());
        app.recents.clear();
        let path = absolute(Path::new("samples/test_sample.bdv"));
        let doc = Document::open(&path).unwrap();
        app.tabs
            .push(BoardTab::new(94, path.clone(), doc, BoardCanvas::new()).into());
        app.current = 1;
        frame(&ctx, &mut app, 1100.0);
        let mut status = Status {
            info: String::new(),
            layer: String::new(),
            zoom: String::new(),
        };

        // Schematic → board: an unknown part keeps the PDF in front and says so.
        app.tabs[0].board_mut().unwrap().mode = ViewMode::Schematic;
        app.tabs[0]
            .board_mut()
            .unwrap()
            .schematic
            .push_event_for_test(SchematicEvent::FindPart("PQ605".into()));
        app.tabs[0]
            .board_mut()
            .unwrap()
            .handle_schematic_events(&mut status);
        assert_eq!(app.tabs[0].board_mut().unwrap().mode, ViewMode::Schematic);
        assert!(app.tabs[0].board_mut().unwrap().board_request.is_none());
        app.collect_toasts();
        assert_eq!(
            app.toast.as_ref().map(|t| t.0.as_str()),
            Some("Part not found on board: PQ605")
        );

        // Board → schematic: nothing in the PDF returns to the board untouched.
        app.apply_toolbar(&ctx, ToolbarAction::PartSearched("C1".into()));
        app.tabs[0].board_mut().unwrap().mode = ViewMode::Schematic;
        app.tabs[0]
            .board_mut()
            .unwrap()
            .schematic
            .push_event_for_test(SchematicEvent::NotFound("C1".into()));
        app.tabs[0]
            .board_mut()
            .unwrap()
            .handle_schematic_events(&mut status);
        assert_eq!(app.tabs[0].board_mut().unwrap().mode, ViewMode::Board);
        assert_eq!(
            app.tabs[0]
                .board_mut()
                .unwrap()
                .canvas
                .selected_part
                .as_deref(),
            Some("C1")
        );
        assert!(
            !app.tabs[0].board_mut().unwrap().board_reset_pending,
            "the board keeps its selection"
        );
        app.collect_toasts();
        assert_eq!(
            app.toast.as_ref().map(|t| t.0.as_str()),
            Some("Not found in schematic: C1")
        );
        // It goes away by itself.
        frame(&ctx, &mut app, 1100.0);
        assert!(app.toast.is_some());
        app.toast = Some((
            "x".into(),
            Instant::now() - std::time::Duration::from_secs(3),
        ));
        frame(&ctx, &mut app, 1100.0);
        assert!(app.toast.is_none());
    }

    #[test]
    fn board_names_resolve_exactly_then_case_insensitively() {
        let names: Vec<String> = ["C1", "c1x", "GND", "Gnd"].map(String::from).to_vec();
        assert_eq!(resolve_name(names.iter(), "Gnd").as_deref(), Some("Gnd"));
        assert_eq!(resolve_name(names.iter(), "gnd").as_deref(), Some("GND"));
        assert_eq!(resolve_name(names.iter(), " c1 ").as_deref(), Some("C1"));
        assert_eq!(resolve_name(names.iter(), "C"), None);
    }

    #[test]
    fn switching_views_starts_clean_sessions() {
        let ctx = Context::default();
        let mut app = BoardViewerApp::new(&ctx, "TEST".into());
        app.recents.clear();
        let path = absolute(Path::new("samples/test_sample.bdv"));
        let doc = Document::open(&path).unwrap();
        app.tabs
            .push(BoardTab::new(97, path.clone(), doc, BoardCanvas::new()).into());
        app.current = 1;
        frame(&ctx, &mut app, 1100.0);
        let mut status = Status {
            info: String::new(),
            layer: String::new(),
            zoom: String::new(),
        };

        // A board session: searched part and net, wiring shown.
        app.toolbar.parts.text = "C1".into();
        app.toolbar.nets.text = "GND".into();
        app.apply_toolbar(&ctx, ToolbarAction::PartSearched("C1".into()));
        app.with_tab(|t| t.canvas.show_wiring_for_part(&t.doc, "C1"));
        let zoom = app.tabs[0].board_mut().unwrap().canvas.zoom;
        let layer = app.tabs[0].board_mut().unwrap().canvas.current_layer;
        assert_eq!(
            app.tabs[0]
                .board_mut()
                .unwrap()
                .canvas
                .selected_part
                .as_deref(),
            Some("C1")
        );
        assert!(app.tabs[0].board_mut().unwrap().canvas.wiring_shown());

        // Clicking BoardView while already on the board keeps everything.
        app.tabs[0].board_mut().unwrap().show_board(&mut status);
        frame(&ctx, &mut app, 1100.0);
        assert_eq!(app.toolbar.parts.text, "C1");
        assert_eq!(
            app.tabs[0]
                .board_mut()
                .unwrap()
                .canvas
                .selected_part
                .as_deref(),
            Some("C1")
        );

        // Board → schematic → board: the board comes back clean, zoom and side kept.
        app.tabs[0].board_mut().unwrap().mode = ViewMode::Schematic;
        app.tabs[0].board_mut().unwrap().show_board(&mut status);
        frame(&ctx, &mut app, 1100.0);
        let tab = app.tabs[0].board().unwrap();
        assert!(app.toolbar.parts.text.is_empty() && app.toolbar.nets.text.is_empty());
        assert_eq!(tab.canvas.selected_part, None);
        assert!(tab.canvas.selected_net.is_empty() && !tab.canvas.wiring_shown());
        assert_eq!(tab.canvas.zoom, zoom);
        assert_eq!(tab.canvas.current_layer, layer);

        // Schematic: a session left behind is cleared on the way back from the board…
        app.tabs[0]
            .board_mut()
            .unwrap()
            .schematic
            .dirty_session_for_test();
        app.tabs[0].board_mut().unwrap().enter_schematic();
        assert!(
            app.tabs[0]
                .board_mut()
                .unwrap()
                .schematic
                .session_is_clean()
        );
        // …but not while the schematic stays in front.
        app.tabs[0]
            .board_mut()
            .unwrap()
            .schematic
            .dirty_session_for_test();
        app.tabs[0].board_mut().unwrap().enter_schematic();
        assert!(
            !app.tabs[0]
                .board_mut()
                .unwrap()
                .schematic
                .session_is_clean()
        );

        // "Find in Parts" clears the old board session, then runs the new search.
        app.tabs[0].board_mut().unwrap().mode = ViewMode::Board;
        app.toolbar.nets.text = "VCC".into();
        app.apply_toolbar(&ctx, ToolbarAction::NetSearched("VCC".into()));
        app.tabs[0].board_mut().unwrap().mode = ViewMode::Schematic;
        app.tabs[0]
            .board_mut()
            .unwrap()
            .schematic
            .push_event_for_test(SchematicEvent::FindPart("U1".into()));
        app.tabs[0]
            .board_mut()
            .unwrap()
            .handle_schematic_events(&mut status);
        frame(&ctx, &mut app, 1100.0);
        assert_eq!(app.tabs[0].board_mut().unwrap().mode, ViewMode::Board);
        assert_eq!(app.toolbar.parts.text, "U1");
        assert_eq!(app.toolbar.nets.text, "VCC");
        assert_eq!(
            app.tabs[0]
                .board_mut()
                .unwrap()
                .canvas
                .selected_part
                .as_deref(),
            Some("U1")
        );
    }

    #[test]
    fn status_bar_and_toolbar_follow_the_view_in_front() {
        let ctx = Context::default();
        let mut app = BoardViewerApp::new(&ctx, "TEST".into());
        app.recents.clear();
        let path = absolute(Path::new("samples/test_sample.bdv"));
        let doc = Document::open(&path).unwrap();
        app.tabs
            .push(BoardTab::new(96, path.clone(), doc, BoardCanvas::new()).into());
        app.current = 1;
        frame(&ctx, &mut app, 1100.0);
        assert!(!app.schematic_shown());
        let (side, zoom) = app.status_sides();
        assert!(side.starts_with("Side: ") && zoom.starts_with("Zoom: "));

        app.tabs[0].board_mut().unwrap().mode = ViewMode::Schematic;
        assert!(app.schematic_shown());
        assert_eq!(app.status_sides(), ("Schematic".to_owned(), String::new()));
        frame(&ctx, &mut app, 1100.0);

        app.tabs[0].board_mut().unwrap().mode = ViewMode::Board;
        frame(&ctx, &mut app, 1100.0);
        assert!(app.status_sides().0.starts_with("Side: "));
        // The Home tab never shows the schematic.
        app.current = 0;
        assert!(!app.schematic_shown());
    }
}
