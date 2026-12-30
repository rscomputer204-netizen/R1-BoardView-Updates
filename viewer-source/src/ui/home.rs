//! Home tab: the R1 Online Library (published models) and
//! the R1 watermark. Models are listed from the public catalog; files download
//! only when the user asks (⋮ → Download), then open with a click.
use super::theme::{self, MUTED, NEON, bold, hex, regular, semibold};
use boardviewer::library::catalog::{Catalog, Model, format_size};
use boardviewer::library::client::{self, Fetched, LocalStatus};
use boardviewer::library::match_info as matching;
use eframe::egui::{
    self, Align2, Color32, Popup, Rect, Sense, Stroke, StrokeKind, TextEdit, TextureHandle, vec2,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

const GREEN: Color32 = Color32::from_rgb(52, 211, 153);
const AMBER: Color32 = Color32::from_rgb(251, 191, 36);
const RED: Color32 = Color32::from_rgb(244, 63, 94);

pub enum HomeAction {
    Browse,
    OpenLocal(PathBuf),
    /// Open a downloaded library model: its board, with its PDF attached.
    OpenModel {
        title: String,
        board: Option<PathBuf>,
        pdf: Option<PathBuf>,
    },
}

struct Download {
    done: u64,
    total: u64,
    cancel: Arc<AtomicBool>,
}

enum LibraryMsg {
    OfflineIndex(u64, Vec<client::OfflineModel>),
    Catalog(Result<Fetched, String>),
    Progress(String, u64, u64),
    Finished(String, Result<(), String>),
}

pub struct Home {
    downloaded: Vec<client::OfflineModel>,
    offline_scan: u64,
    offline_problem: Option<String>,
    search: String,
    downloaded_only: bool,
    downloaded_search: String,
    local_search: String,
    pub show_local: bool,
    dir: PathBuf,
    catalog: Option<Catalog>,
    offline: bool,
    fetching: bool,
    started: bool,
    status: HashMap<String, LocalStatus>,
    downloads: HashMap<String, Download>,
    notice: Option<(bool, String)>,
    tx: Sender<LibraryMsg>,
    rx: Receiver<LibraryMsg>,
    /// Where each card was drawn last frame (automated tests click them).
    #[cfg(test)]
    rows: Vec<(String, Rect)>,
}

impl Default for Home {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            downloaded: Vec::new(),
            offline_scan: 0,
            offline_problem: None,
            search: String::new(),
            downloaded_only: false,
            downloaded_search: String::new(),
            local_search: String::new(),
            show_local: true,
            dir: client::library_dir(),
            catalog: None,
            offline: false,
            fetching: false,
            started: false,
            status: HashMap::new(),
            downloads: HashMap::new(),
            notice: None,
            tx,
            rx,
            #[cfg(test)]
            rows: Vec::new(),
        }
    }
}

impl Home {
    fn refresh_downloaded(&mut self, ctx: &egui::Context) {
        self.offline_scan += 1;
        let generation = self.offline_scan;
        let (dir, tx, wake) = (self.dir.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(LibraryMsg::OfflineIndex(
                generation,
                client::offline_models(&dir),
            ));
            wake.request_repaint();
        });
    }
    /// Fetching the list or downloading files (keeps automated snapshots waiting).
    pub fn busy(&self) -> bool {
        self.fetching || !self.downloads.is_empty() || !self.started
    }

    /// Load the catalog in the background (first show and ⟳).
    pub fn refresh(&mut self, ctx: &egui::Context) {
        if self.fetching {
            return;
        }
        self.started = true;
        self.fetching = true;
        let (tx, dir, ctx) = (self.tx.clone(), self.dir.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(LibraryMsg::Catalog(client::fetch_catalog(&dir)));
            ctx.request_repaint();
        });
    }

    /// Process background results; call every frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        if self.offline_scan == 0 {
            self.refresh_downloaded(ctx);
        }
        // Unit tests never reach for the network.
        if !self.started && !cfg!(test) {
            self.refresh(ctx);
        }
        while let Ok(message) = self.rx.try_recv() {
            match message {
                LibraryMsg::OfflineIndex(generation, rows) => {
                    if generation == self.offline_scan {
                        self.downloaded = rows;
                    }
                }
                LibraryMsg::Catalog(result) => {
                    self.fetching = false;
                    match result {
                        Ok(fetched) => {
                            self.offline = fetched.offline;
                            self.catalog = Some(fetched.catalog);
                            self.update_status();
                        }
                        Err(error) => self.notice = Some((false, error)),
                    }
                }
                LibraryMsg::Progress(id, done, total) => {
                    if let Some(download) = self.downloads.get_mut(&id) {
                        download.done = done;
                        download.total = total;
                    }
                }
                LibraryMsg::Finished(id, result) => {
                    self.downloads.remove(&id);
                    self.refresh_downloaded(ctx);
                    let title = self.title_of(&id);
                    self.notice = Some(match result {
                        Ok(()) => (true, format!("\"{title}\" downloaded — click it to open.")),
                        Err(error) => (false, error),
                    });
                    self.update_status();
                }
            }
        }
    }

    fn title_of(&self, id: &str) -> String {
        self.catalog
            .as_ref()
            .and_then(|c| c.find(id))
            .map(|m| m.title.clone())
            .unwrap_or_default()
    }

    fn update_status(&mut self) {
        self.status = self
            .catalog
            .iter()
            .flat_map(|c| c.models.iter())
            .map(|m| (m.id.clone(), client::local_status(&self.dir, m)))
            .collect();
    }

    /// Start downloading a model (⋮ → Download / Update).
    pub fn download(&mut self, ctx: &egui::Context, model: &Model) {
        if self.downloads.contains_key(&model.id) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.downloads.insert(
            model.id.clone(),
            Download {
                done: 0,
                total: model.total_size(),
                cancel: cancel.clone(),
            },
        );
        self.notice = None;
        let (tx, dir, ctx, model) = (
            self.tx.clone(),
            self.dir.clone(),
            ctx.clone(),
            model.clone(),
        );
        std::thread::spawn(move || {
            let mut last = 0;
            let mut progress = |done: u64, total: u64| {
                // Repaint about every 64 KB, not for every chunk.
                if done - last >= 64 * 1024 || done == total {
                    last = done;
                    let _ = tx.send(LibraryMsg::Progress(model.id.clone(), done, total));
                    ctx.request_repaint();
                }
            };
            let result = client::download(&dir, &model, &mut progress, &cancel);
            let _ = tx.send(LibraryMsg::Finished(model.id.clone(), result));
            ctx.request_repaint();
        });
    }

    fn open_action(&self, model: &Model) -> HomeAction {
        let (board, pdf) = client::local_files(&self.dir, model);
        HomeAction::OpenModel {
            title: model.title.clone(),
            board,
            pdf,
        }
    }

    /// Automated checks: first model whose title starts with `prefix`.
    pub fn find_model(&self, prefix: &str) -> Option<Model> {
        self.catalog
            .as_ref()?
            .models
            .iter()
            .find(|m| m.title.starts_with(prefix))
            .cloned()
    }

    /// Automated checks: the open action for a downloaded model.
    pub fn qa_open(&self, prefix: &str) -> Option<HomeAction> {
        let model = self.find_model(prefix)?;
        (self.status.get(&model.id) != Some(&LocalStatus::NotDownloaded))
            .then(|| self.open_action(&model))
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        watermark: Option<&TextureHandle>,
        recents: &[String],
    ) -> Option<HomeAction> {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let mut action = None;
        let area = ui.max_rect().shrink2(vec2(30.0, 25.0));
        let left = Rect::from_min_size(area.min, vec2(500.0, area.height()));
        let right = Rect::from_min_max(egui::pos2(left.max.x + 20.0, area.min.y), area.max);

        ui.painter().rect(
            left,
            8.0,
            hex(0x12161a),
            Stroke::new(1.0, hex(0x1f272e)),
            StrokeKind::Inside,
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(left.shrink(18.0)), |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                if theme::text_button(
                    ui,
                    "Online Library",
                    vec2(108.0, 27.0),
                    !self.show_local,
                    true,
                )
                .clicked()
                {
                    self.show_local = false;
                }
                if !self.show_local && self.fetching {
                    ui.spinner();
                } else if !self.show_local
                    && ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("⟳").font(bold(14.0)).color(MUTED),
                            )
                            .frame(false),
                        )
                        .on_hover_text("Refresh the list")
                        .clicked()
                {
                    self.refresh(&ctx);
                }
                if theme::text_button(
                    ui,
                    "Offline Library",
                    vec2(108.0, 27.0),
                    self.show_local,
                    true,
                )
                .clicked()
                {
                    self.show_local = true;
                }
                if self.show_local {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::outline_button(ui, "Open File...")
                            .on_hover_text("Open a board or PDF. Ctrl+click one of each to open them together.")
                            .clicked() {
                            action = Some(HomeAction::Browse);
                        }
                    });
                }
            });
            if self.show_local {
                if let Some(local) = self.local_library(ui, recents) {
                    action = Some(local);
                }
                return;
            }
            let (query, hint) = if self.downloaded_only {
                (&mut self.downloaded_search, "Search downloaded models...")
            } else {
                (&mut self.search, "Search models...")
            };
            ui.add(
                TextEdit::singleline(query)
                    .hint_text(hint)
                    .desired_width(f32::INFINITY)
                    .margin(vec2(10.0, 7.0))
                    .background_color(hex(0x0d1114)),
            );
            self.status_line(ui);
            let list_height = (ui.available_height() - 30.0).max(40.0);
            #[cfg(test)]
            self.rows.clear();
            let query = if self.downloaded_only { &self.downloaded_search } else { &self.search };
            let models: Vec<Model> = self
                .catalog
                .as_ref()
                .map(|c| c.search(query).into_iter()
                    .filter(|m| !self.downloaded_only || self.has_download(&m.id))
                    .cloned().collect())
                .unwrap_or_default();
            egui::ScrollArea::vertical()
                .id_salt(("online-library-list", self.downloaded_only))
                .max_height(list_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    if let Some(catalog) = &self.catalog
                        && models.is_empty()
                    {
                        ui.label(
                            egui::RichText::new(if catalog.models.is_empty() {
                                "The library is empty for now."
                            } else if self.downloaded_only && self.downloaded_search.trim().is_empty() {
                                "No downloaded models yet. Choose Show all to browse the library."
                            } else if self.downloaded_only {
                                "No downloaded models match the search."
                            } else {
                                "No model matches the search."
                            })
                            .color(Color32::from_rgb(90, 110, 127)),
                        );
                    }
                    for model in &models {
                        if let Some(chosen) = self.model_row(ui, &ctx, model) {
                            action = Some(chosen);
                        }
                    }
                });
            let tip_rect = Rect::from_min_max(
                egui::pos2(left.min.x + 18.0, left.max.y - 34.0),
                egui::pos2(left.max.x - 18.0, left.max.y - 14.0),
            );
            ui.painter().text(
                tip_rect.left_center(),
                Align2::LEFT_CENTER,
                "Tip: Click a model to download it, click again to open it.",
                regular(11.0),
                hex(0x5a6e7f),
            );
        });

        if let Some(texture) = watermark
            && right.width() > 60.0
            && right.height() > 60.0
        {
            let size = texture.size_vec2();
            let scale = (right.width() / size.x).min(right.height() / size.y);
            let image = Rect::from_center_size(right.center(), size * scale);
            // The artwork already has a transparent backdrop. Keep its cyan
            // traces readable on the dark home screen, without eclipsing the list.
            let tint = Color32::from_white_alpha(150);
            ui.painter().image(
                texture.id(),
                image,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                tint,
            );
        }
        action
    }

    /// Show completed downloads as models and local file history separately.
    fn local_library(&mut self, ui: &mut egui::Ui, recents: &[String]) -> Option<HomeAction> {
        let mut action = None;
        ui.add(
            TextEdit::singleline(&mut self.local_search)
                .id_salt("local-history-search")
                .hint_text("Search local files or folders...")
                .desired_width(f32::INFINITY)
                .margin(vec2(10.0, 7.0))
                .background_color(hex(0x0d1114)),
        );
        ui.label(
            egui::RichText::new(format!(
                "{} downloaded model(s) · {} recent local file(s)",
                self.downloaded.len(),
                recents.len()
            ))
            .color(MUTED),
        );
        let query = self.local_search.trim().to_lowercase();
        if let Some(message) = &self.offline_problem {
            ui.colored_label(AMBER, message);
        }
        let mut stale_download = false;
        egui::ScrollArea::vertical().id_salt("local-history-rows").auto_shrink([false, false]).show(ui, |ui| {
            let mut any = false;
            for model in &self.downloaded {
                let title = self.catalog.as_ref().and_then(|c| c.find(&model.id)).map_or(model.title.as_str(), |m| &m.title);
                let names = model.board.iter().chain(model.pdf.iter()).filter_map(|p| p.file_name()).map(|s| s.to_string_lossy()).collect::<Vec<_>>().join(" · ");
                if !query.is_empty() && !title.to_lowercase().contains(&query) && !names.to_lowercase().contains(&query) { continue; }
                any = true;
                let kind = match (model.board.is_some(), model.pdf.is_some()) {
                    (true, true) => "BoardView + PDF", (true, false) => "BoardView", _ => "PDF"
                };
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::click());
                let p = ui.painter_at(rect);
                p.rect(rect, 6.0, hex(0x171d23), Stroke::new(1.0, if response.hovered() { NEON } else { hex(0x263039) }), StrokeKind::Inside);
                let x = rect.left() + 12.0;
                p.text(egui::pos2(x, rect.center().y - 1.0), Align2::LEFT_BOTTOM, title, bold(13.0), hex(0xf1f5f9));
                p.text(egui::pos2(x, rect.center().y + 2.0), Align2::LEFT_TOP, format!("Downloaded · {kind} · {names}"), regular(11.0), GREEN);
                if response.on_hover_text(names).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    if model.board.iter().chain(model.pdf.iter()).all(|p| p.is_file()) {
                        self.offline_problem = None;
                        action = Some(HomeAction::OpenModel {title: title.to_owned(), board: model.board.clone(), pdf: model.pdf.clone()});
                    } else {
                        self.offline_problem = Some("A downloaded file is missing. Download the model again from Online Library.".into());
                        stale_download = true;
                    }
                }
            }
            for recent in recents.iter().filter(|s| query.is_empty() || s.to_lowercase().contains(&query)) {
                any = true;
                let path = Path::new(recent);
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let ext = path.extension().unwrap_or_default().to_string_lossy().to_uppercase();
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::click());
                let p = ui.painter_at(rect);
                p.rect(rect, 6.0, hex(0x171d23), Stroke::new(1.0, if response.hovered() { NEON } else { hex(0x263039) }), StrokeKind::Inside);
                let badge = Rect::from_center_size(rect.left_center() + vec2(36.0, 0.0), vec2(48.0, 24.0));
                p.rect(badge, 4.0, hex(0x1b2e38), Stroke::new(1.0, theme::TEAL), StrokeKind::Inside);
                p.text(badge.center(), Align2::CENTER_CENTER, ext, bold(10.0), NEON);
                let x = rect.left() + 70.0;
                p.text(egui::pos2(x, rect.center().y - 1.0), Align2::LEFT_BOTTOM, name, bold(13.0), hex(0xf1f5f9));
                p.text(egui::pos2(x, rect.center().y + 2.0), Align2::LEFT_TOP, path.parent().unwrap_or(path).display().to_string(), regular(11.0), MUTED);
                if response.on_hover_text(recent).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    action = Some(HomeAction::OpenLocal(path.to_owned()));
                }
            }
            if !any {
                ui.label(if recents.is_empty() && self.downloaded.is_empty() { "Use Open File for a local board or PDF, or download a model from Online Library." } else { "No offline files match this search." });
            }
        });
        if stale_download {
            self.refresh_downloaded(ui.ctx());
        }
        action
    }

    fn has_download(&self, id: &str) -> bool {
        matches!(
            self.status.get(id),
            Some(LocalStatus::Downloaded | LocalStatus::UpdateAvailable)
        )
    }

    fn status_line(&mut self, ui: &mut egui::Ui) {
        if let Some(catalog) = &self.catalog {
            let count = catalog.models.len();
            let downloaded = self
                .status
                .values()
                .filter(|s| **s != LocalStatus::NotDownloaded)
                .count();
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(format!("{count} model(s) ·"))
                        .font(semibold(11.5))
                        .color(MUTED),
                );
                let caption = egui::RichText::new(format!("{downloaded} downloaded"))
                    .font(semibold(11.5))
                    .color(NEON)
                    .underline();
                if ui
                    .selectable_label(self.downloaded_only, caption)
                    .on_hover_text(if self.downloaded_only {
                        "Show all models"
                    } else {
                        "Show downloaded models only"
                    })
                    .clicked()
                {
                    self.downloaded_only = !self.downloaded_only;
                    self.downloaded_search.clear();
                }
                if self.downloaded_only && ui.small_button("Show all").clicked() {
                    self.downloaded_only = false;
                }
                if self.offline {
                    ui.colored_label(AMBER, "offline (last saved list)");
                }
            });
        } else if self.fetching {
            ui.colored_label(MUTED, "Loading the library...");
        }
        if let Some((ok, message)) = &self.notice {
            ui.label(
                egui::RichText::new(message)
                    .font(semibold(11.5))
                    .color(if *ok { GREEN } else { RED }),
            );
        }
    }

    fn model_row(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        model: &Model,
    ) -> Option<HomeAction> {
        let mut action = None;
        let status = self
            .status
            .get(&model.id)
            .copied()
            .unwrap_or(LocalStatus::NotDownloaded);
        let downloading = self.downloads.get(&model.id).map(|d| (d.done, d.total));
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::click());
        #[cfg(test)]
        self.rows.push((model.id.clone(), rect));
        let dots_rect =
            Rect::from_center_size(rect.right_center() - vec2(22.0, 0.0), vec2(28.0, 32.0));
        let dots = ui.interact(
            dots_rect,
            ui.id().with(("model-menu", &model.id)),
            Sense::click(),
        );
        let hovered = response.hovered() || dots.hovered();
        let painter = ui.painter();
        let (fill, border) = if hovered {
            (hex(0x1c252d), NEON)
        } else {
            (hex(0x171d23), hex(0x202932))
        };
        painter.rect(
            rect,
            6.0,
            fill,
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );

        // Badges: board type and PDF.
        let mut x = rect.min.x + 14.0;
        let mut badge = |label: &str| {
            let width = if label.len() > 3 { 48.0 } else { 42.0 };
            let r = Rect::from_min_size(egui::pos2(x, rect.center().y - 13.0), vec2(width, 26.0));
            painter.rect(
                r,
                4.0,
                hex(0x1b2e38),
                Stroke::new(1.0, theme::TEAL),
                StrokeKind::Inside,
            );
            painter.text(r.center(), Align2::CENTER_CENTER, label, bold(10.0), NEON);
            x = r.max.x + 6.0;
        };
        if let Some(kind) = model.board_badge() {
            badge(&kind);
        }
        if model.pdf.is_some() {
            badge("PDF");
        }
        let text_left = x + 6.0;
        // "Match 92%" on the right, coloured by how well board and PDF agree.
        let mut text_right = dots_rect.min.x - 4.0;
        if let Some(info) = &model.match_info {
            let color = match info.score {
                Some(score) if score >= matching::GOOD_FROM => GREEN,
                Some(score) if score >= matching::WARN_BELOW => AMBER,
                Some(_) => RED,
                None => hex(0x8aa0b2),
            };
            let shown = painter.text(
                egui::pos2(dots_rect.min.x - 8.0, rect.center().y),
                Align2::RIGHT_CENTER,
                info.label(),
                bold(11.5),
                color,
            );
            text_right = shown.min.x - 10.0;
        }
        let clip = painter.with_clip_rect(Rect::from_min_max(
            egui::pos2(text_left, rect.min.y),
            egui::pos2(text_right, rect.max.y),
        ));
        clip.text(
            egui::pos2(text_left, rect.center().y - 1.0),
            Align2::LEFT_BOTTOM,
            &model.title,
            bold(13.0),
            hex(0xf1f5f9),
        );
        let (line, color) = match (downloading, status) {
            (Some((done, total)), _) => (
                format!(
                    "Downloading {}%  ·  {} / {}",
                    (done * 100).checked_div(total).unwrap_or(0),
                    format_size(done),
                    format_size(total)
                ),
                theme::CYAN,
            ),
            (None, LocalStatus::Downloaded) => (
                format!("✓ Downloaded  ·  {}", format_size(model.total_size())),
                GREEN,
            ),
            (None, LocalStatus::UpdateAvailable) => {
                ("⟳ Update available — ⋮ → Update".to_owned(), AMBER)
            }
            (None, LocalStatus::NotDownloaded) => {
                let mut line = format!("Click to download  ·  {}", format_size(model.total_size()));
                if !model.description.is_empty() {
                    line = format!("{line}  ·  {}", model.description.replace('\n', " "));
                }
                (line, hex(0x64748b))
            }
        };
        clip.text(
            egui::pos2(text_left, rect.center().y + 3.0),
            Align2::LEFT_TOP,
            line,
            regular(11.0),
            color,
        );
        if let Some((done, total)) = downloading {
            let bar = Rect::from_min_max(
                egui::pos2(rect.min.x + 6.0, rect.max.y - 5.0),
                egui::pos2(rect.max.x - 6.0, rect.max.y - 3.0),
            );
            painter.rect_filled(bar, 1.0, hex(0x24303a));
            let share = if total > 0 {
                done as f32 / total as f32
            } else {
                0.0
            };
            let mut filled = bar;
            filled.max.x = bar.min.x + bar.width() * share.clamp(0.0, 1.0);
            painter.rect_filled(filled, 1.0, NEON);
        }
        // The ⋮ button: three dots.
        let dot_color = if dots.hovered() { NEON } else { hex(0x8aa0b2) };
        if dots.hovered() {
            painter.rect_filled(dots_rect, 4.0, hex(0x24303a));
        }
        for dy in [-6.0, 0.0, 6.0] {
            painter.circle_filled(dots_rect.center() + vec2(0.0, dy), 2.0, dot_color);
        }
        if hovered {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // Clicking the card opens a downloaded model, or starts downloading it.
        if response.clicked() && downloading.is_none() {
            if status == LocalStatus::NotDownloaded {
                self.download(ctx, model);
            } else {
                action = Some(self.open_action(model));
            }
        }
        Popup::menu(&dots).show(|ui| {
            ui.set_min_width(190.0);
            if downloading.is_some() {
                if ui.button("✕  Cancel download").clicked()
                    && let Some(download) = self.downloads.get(&model.id)
                {
                    download.cancel.store(true, Ordering::Relaxed);
                }
                return;
            }
            match status {
                LocalStatus::NotDownloaded => {
                    if ui
                        .button(format!(
                            "⬇  Download  ({})",
                            format_size(model.total_size())
                        ))
                        .clicked()
                    {
                        self.download(ctx, model);
                    }
                }
                LocalStatus::Downloaded | LocalStatus::UpdateAvailable => {
                    if ui.button("▶  Open").clicked() {
                        action = Some(self.open_action(model));
                    }
                    if status == LocalStatus::UpdateAvailable
                        && ui.button("⬇  Update to the new version").clicked()
                    {
                        self.download(ctx, model);
                    }
                    if ui.button("🗑  Delete downloaded files").clicked() {
                        self.notice = Some(match client::delete_local(&self.dir, model) {
                            Ok(()) => (
                                true,
                                format!(
                                    "Removed the files of \"{}\" from this computer.",
                                    model.title
                                ),
                            ),
                            Err(error) => (false, error),
                        });
                        self.update_status();
                        self.refresh_downloaded(ui.ctx());
                    }
                }
            }
            ui.separator();
            let mut details = Vec::new();
            if let Some(board) = &model.board {
                details.push(format!(
                    "Boardview: {} ({})",
                    board.original_name,
                    format_size(board.size)
                ));
            }
            if let Some(pdf) = &model.pdf {
                details.push(format!(
                    "Schematic: {} ({})",
                    pdf.original_name,
                    format_size(pdf.size)
                ));
            }
            if !model.description.is_empty() {
                details.push(model.description.clone());
            }
            for line in details {
                ui.label(egui::RichText::new(line).font(regular(11.0)).color(MUTED));
            }
        });
        let mut tip = model.title.clone();
        if let Some(info) = &model.match_info {
            tip.push_str(&format!("\n\n{}", info.label()));
            for line in info.details() {
                tip.push('\n');
                tip.push_str(&line);
            }
        }
        let _ = response.on_hover_text(tip);
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boardviewer::library::catalog::LibraryFile;

    fn model(id: &str) -> Model {
        Model {
            id: id.into(),
            title: format!("Model {id}"),
            description: String::new(),
            added: String::new(),
            updated: String::new(),
            match_info: None,
            release_id: 1,
            tag: format!("m-{id}"),
            board: Some(LibraryFile {
                name: "board.cad".into(),
                original_name: "board.cad".into(),
                size: 10,
                sha256: "00".into(),
                // Nothing listens here: the download fails at once, offline.
                url: "http://127.0.0.1:9/board.cad".into(),
                asset_id: 1,
            }),
            pdf: None,
        }
    }

    fn frame(ctx: &egui::Context, home: &mut Home, events: Vec<egui::Event>) -> Option<HomeAction> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 700.0))),
            events,
            ..Default::default()
        };
        let mut action = None;
        let _ = ctx.run_ui(input, |ui| action = home.show(ui, None, &[]));
        action
    }

    fn click(ctx: &egui::Context, home: &mut Home, at: egui::Pos2) -> Option<HomeAction> {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(ctx, home, vec![egui::Event::PointerMoved(at)]);
        frame(ctx, home, vec![button(true)]);
        frame(ctx, home, vec![button(false)])
    }

    #[test]
    fn completed_download_is_clickable_offline_without_opening_it_online_first() {
        let cache = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut home = Home {
            dir: cache.path().into(),
            started: true,
            ..Default::default()
        };
        home.poll(&ctx); // Start the first, possibly empty index.
        let folder = cache.path().join("models/new-model");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("A.bdv"), b"board").unwrap();
        std::fs::write(folder.join("A.pdf"), b"pdf").unwrap();
        std::fs::write(
            folder.join("installed.json"),
            r#"{"title":"New model A", "board":"A.bdv", "pdf":"A.pdf"}"#,
        )
        .unwrap();
        home.tx
            .send(LibraryMsg::Finished("new-model".into(), Ok(())))
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while home.downloaded.is_empty() {
            home.poll(&ctx);
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 700.0))),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            home.show(ui, None, &[]);
        });
        let at = output
            .shapes
            .into_iter()
            .find_map(|clipped| match clipped.shape {
                egui::Shape::Text(s) if s.galley.job.text == "New model A" => {
                    Some(s.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("downloaded model must be rendered without a catalog or recent history");
        match click(&ctx, &mut home, at) {
            Some(HomeAction::OpenModel { board, pdf, .. }) => {
                assert_eq!(board, Some(folder.join("A.bdv")));
                assert_eq!(pdf, Some(folder.join("A.pdf")));
            }
            _ => panic!("offline row must open its cached pair"),
        }
        assert!(home.downloads.is_empty());
    }

    fn labels(ctx: &egui::Context, home: &mut Home) -> HashMap<String, egui::Pos2> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 700.0))),
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            home.show(ui, None, &[]);
        })
        .shapes
        .into_iter()
        .filter_map(|clipped| match clipped.shape {
            egui::Shape::Text(shape) => Some((
                shape.galley.job.text.clone(),
                shape.visual_bounding_rect().center(),
            )),
            _ => None,
        })
        .collect::<HashMap<_, _>>()
    }

    #[test]
    fn downloaded_count_toggles_the_online_list_without_downloading() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut home = Home {
            show_local: false,
            started: true,
            offline_scan: 1,
            ..Home::default()
        };
        let mut catalog = Catalog::new();
        catalog.models = ["saved", "older", "remote"].map(model).to_vec();
        home.catalog = Some(catalog);
        home.status.insert("saved".into(), LocalStatus::Downloaded);
        home.status
            .insert("older".into(), LocalStatus::UpdateAvailable);
        home.status
            .insert("remote".into(), LocalStatus::NotDownloaded);
        home.notice = Some((true, "Download finished".into()));
        home.search = "remote".into();

        let all = labels(&ctx, &mut home);
        assert!(all.contains_key("Download finished"));
        click(&ctx, &mut home, all["2 downloaded"]);
        let filtered = labels(&ctx, &mut home);
        assert!(filtered.contains_key("Show all"));
        assert_eq!(
            home.rows
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>(),
            ["saved", "older"]
        );
        home.downloaded_search = "older".into();
        let searched = labels(&ctx, &mut home);
        assert_eq!(home.rows.len(), 1);
        assert_eq!(home.rows[0].0, "older");
        click(&ctx, &mut home, searched["2 downloaded"]);
        assert!(!home.downloaded_only && !home.show_local);
        assert_eq!(home.search, "remote");
        assert_eq!(home.rows[0].0, "remote");

        home.status.clear();
        let empty = labels(&ctx, &mut home);
        click(&ctx, &mut home, empty["0 downloaded"]);
        let filtered = labels(&ctx, &mut home);
        assert!(home.downloaded_only && home.rows.is_empty());
        assert!(
            filtered
                .contains_key("No downloaded models yet. Choose Show all to browse the library.")
        );
        click(&ctx, &mut home, filtered["Show all"]);
        assert!(!home.downloaded_only && home.downloads.is_empty());
    }

    #[test]
    fn startup_opens_local_and_switching_scopes_the_file_button_and_search() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut home = Home::default();
        let local = labels(&ctx, &mut home);
        assert!(home.show_local && local.contains_key("Open File..."));
        assert!(local.contains_key("Search local files or folders..."));
        click(&ctx, &mut home, local["Online Library"]);
        let online = labels(&ctx, &mut home);
        assert!(!home.show_local && !online.contains_key("Open File..."));
        assert!(online.contains_key("Search models..."));
        click(&ctx, &mut home, online["Offline Library"]);
        let local_again = labels(&ctx, &mut home);
        assert!(local_again.contains_key("Open File..."));
        assert!(local_again.contains_key("Search local files or folders..."));
    }

    #[test]
    fn clicking_a_card_downloads_it_or_opens_it() {
        let dir = std::env::temp_dir().join(format!("r1-home-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut home = Home {
            dir: dir.clone(),
            show_local: false,
            started: true,
            ..Default::default()
        };
        let mut catalog = Catalog::new();
        catalog.models = vec![model("first"), model("second")];
        home.catalog = Some(catalog);
        home.update_status();
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        frame(&ctx, &mut home, vec![]);
        let row = |home: &Home, id: &str| home.rows.iter().find(|(r, _)| r == id).unwrap().1;

        // Not downloaded: a click starts the download (no menu, nothing opened).
        let target = row(&home, "second").left_center() + vec2(200.0, 0.0);
        let action = click(&ctx, &mut home, target);
        assert!(action.is_none());
        assert!(home.downloads.contains_key("second") || home.notice.is_some());
        assert!(!home.downloads.contains_key("first"));

        // Downloaded: a click opens it with its files.
        let folder = client::model_dir(&dir, &home.find_model("Model first").unwrap());
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("board.cad"), b"x").unwrap();
        std::fs::write(
            folder.join("installed.json"),
            r#"{"board":"board.cad","board_sha256":"00"}"#,
        )
        .unwrap();
        home.update_status();
        let target = row(&home, "first").left_center() + vec2(200.0, 0.0);
        match click(&ctx, &mut home, target) {
            Some(HomeAction::OpenModel { board, pdf, .. }) => {
                assert_eq!(board, Some(folder.join("board.cad")));
                assert_eq!(pdf, None);
            }
            _ => panic!("a downloaded model must open on click"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
