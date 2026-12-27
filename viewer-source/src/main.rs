#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod ui;

use app::BoardViewerApp;
use eframe::{Renderer, egui};
use image::ImageEncoder;
use std::cell::{Cell, OnceCell};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::{Duration, Instant};

const DISPLAY_NAME: &str = "R1 BoardViewer";

#[derive(Default)]
struct Launch {
    board: Option<PathBuf>,
    live_demo: bool,
    schematic: Option<PathBuf>,
    renderer: Option<Renderer>,
    snapshot: Option<PathBuf>,
}

impl Launch {
    fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut options = Self::default();
        let mut args = args.into_iter();
        while let Some(value) = args.next() {
            if value == "--live-demo" {
                options.live_demo = true;
            } else if value == "--schematic" {
                let path = PathBuf::from(args.next().ok_or("Missing schematic PDF path")?);
                if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
                    return Err("Expected a PDF for --schematic".into());
                }
                options.schematic = Some(path);
            } else if value == "--renderer" {
                options.renderer = match args.next().as_deref().and_then(|s| s.to_str()) {
                    Some("wgpu") => Some(Renderer::Wgpu),
                    Some("glow") => Some(Renderer::Glow),
                    Some("auto") => None,
                    _ => return Err("Use --renderer auto, wgpu or glow.".into()),
                };
            } else if value == "--snapshot" {
                let path = PathBuf::from(
                    args.next()
                        .ok_or("Expected a new PNG path after --snapshot.")?,
                );
                if path.exists()
                    || !path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                {
                    return Err("Snapshot output must be a new PNG file.".into());
                }
                options.snapshot = Some(path);
            } else if options.board.is_none() && !value.to_string_lossy().starts_with("--") {
                options.board = Some(value.into());
            } else {
                return Err("Usage: BoardViewer [--renderer auto|wgpu|glow] [--snapshot preview.png] [board]".into());
            }
        }
        if options.schematic.is_some() && (options.board.is_none() || !options.live_demo) {
            return Err("--schematic requires a board and --live-demo".into());
        }
        if options.live_demo && options.snapshot.is_some() {
            return Err("Live demo and snapshot modes are separate".into());
        }
        Ok(options)
    }
}

/// Opt-in check of the native renderer: saves the real window frame after loading.
struct Snapshot {
    path: PathBuf,
    outcome: Rc<OnceCell<Result<(), String>>>,
    started: Instant,
    ready_frames: usize,
    actions: Vec<String>,
    shoot_next: bool,
    immediate_done: bool,
}

impl Snapshot {
    fn update(&mut self, ctx: &egui::Context, viewer: &mut BoardViewerApp) {
        if self.outcome.get().is_some() {
            return;
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|event| match event {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        let result = if let Some(error) = viewer.error() {
            Err(error.to_owned())
        } else if let Some(image) = image {
            self.write(&image)
                .map_err(|e| format!("Snapshot failed: {e}"))
        } else if self.started.elapsed() > Duration::from_secs(30) {
            Err("Timed out waiting for the loaded frame.".into())
        } else {
            if self.shoot_next {
                // Capture the very next frame after the last action (to catch one-frame glitches).
                self.shoot_next = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            } else if !viewer.loading() || self.immediate_done {
                self.ready_frames += 1;
                // QA actions run one at a time, each after the previous load or render settles.
                if self.ready_frames >= 2 && !self.actions.is_empty() {
                    let action = self.actions.remove(0);
                    viewer.qa_action(ctx, &action);
                    self.ready_frames = 0;
                    if self.actions.is_empty()
                        && std::env::var_os("BOARDVIEWER_QA_IMMEDIATE").is_some()
                    {
                        self.shoot_next = true;
                        self.immediate_done = true;
                    }
                } else if !self.immediate_done && self.ready_frames == 6 && self.actions.is_empty()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
                }
            }
            ctx.request_repaint_after(Duration::from_millis(40));
            return;
        };
        let _ = self.outcome.set(result);
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn write(&self, frame: &egui::ColorImage) -> image::ImageResult<()> {
        let file = std::fs::File::create_new(&self.path)?;
        image::codecs::png::PngEncoder::new(file).write_image(
            frame.as_raw(),
            frame.width() as u32,
            frame.height() as u32,
            image::ExtendedColorType::Rgba8,
        )
    }
}

struct Desktop {
    viewer: BoardViewerApp,
    snapshot: Option<Snapshot>,
}

impl eframe::App for Desktop {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.viewer.tick(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.viewer.show(ui);
        boardviewer::updates::acknowledge_frame();
        if let Some(snapshot) = self.snapshot.as_mut() {
            snapshot.update(ui.ctx(), &mut self.viewer);
        }
    }
}

fn start(options: &Launch, renderer: Renderer, initialized: &Cell<bool>) -> Result<(), String> {
    let icon = image::load_from_memory_with_format(
        include_bytes!("../assets/icon.ico"),
        image::ImageFormat::Ico,
    )
    .ok()
    .map(|i| i.into_rgba8());
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(DISPLAY_NAME)
        .with_inner_size([1100.0, 720.0])
        .with_min_inner_size([760.0, 480.0])
        .with_drag_and_drop(true);
    if let Some(image) = icon.as_ref() {
        viewport = viewport.with_icon(egui::IconData {
            rgba: image.as_raw().clone(),
            width: image.width(),
            height: image.height(),
        });
    }
    let native = eframe::NativeOptions {
        viewport,
        renderer,
        centered: true,
        ..Default::default()
    };
    let outcome = Rc::new(OnceCell::new());
    let completion = Rc::clone(&outcome);
    let run = eframe::run_native(
        "BoardViewer",
        native,
        Box::new(move |cc| {
            initialized.set(true);
            let backend = match &cc.wgpu_render_state {
                Some(state) => format!("Renderer: WGPU / {:?}", state.adapter.get_info().backend),
                None => "Renderer: OpenGL".into(),
            };
            let mut viewer = BoardViewerApp::new(&cc.egui_ctx, backend);
            if options.live_demo { viewer.start_live_demo(&cc.egui_ctx); }
            if let Some(board) = &options.board {
                if let Some(pdf) = &options.schematic {
                    viewer.open_demo_pair(&cc.egui_ctx, board, pdf);
                } else {
                    viewer.open(&cc.egui_ctx, board);
                }
            }
            let snapshot = options.snapshot.clone().map(|path| Snapshot {
                path,
                outcome: completion,
                started: Instant::now(),
                ready_frames: 0,
                shoot_next: false,
                immediate_done: false,
                actions: std::env::var("BOARDVIEWER_QA_ACTIONS")
                    .unwrap_or_default()
                    .split(';')
                    .filter(|a| !a.is_empty())
                    .map(str::to_owned)
                    .collect(),
            });
            Ok(Box::new(Desktop { viewer, snapshot }))
        }),
    );
    run.map_err(|error| format!("{renderer:?}: {error}"))?;
    if options.snapshot.is_some() {
        return outcome
            .get()
            .cloned()
            .unwrap_or_else(|| Err("Window closed before rendering a frame.".into()));
    }
    Ok(())
}

fn run(options: Launch) -> Result<(), String> {
    let initialized = Cell::new(false);
    let result = start(
        &options,
        options.renderer.unwrap_or(Renderer::Wgpu),
        &initialized,
    );
    // Retry with OpenGL only when the graphics backend failed to start.
    if options.renderer.is_none()
        && !initialized.get()
        && let Err(error) = result
    {
        eprintln!("{error}; trying OpenGL");
        return start(&options, Renderer::Glow, &initialized)
            .map_err(|fallback| format!("{error}\n{fallback}"));
    }
    result
}

fn main() -> ExitCode {
    if boardviewer::updates::launch_active() { return ExitCode::SUCCESS; }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let interactive = !args.iter().any(|a| a == "--snapshot");
    match Launch::parse(args).and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            if interactive {
                rfd::MessageDialog::new()
                    .set_title(format!("{DISPLAY_NAME} could not start"))
                    .set_level(rfd::MessageLevel::Error)
                    .set_description(error)
                    .show();
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_options_keep_unicode_paths() {
        let options =
            Launch::parse(["--renderer", "glow", "নমুনা বোর্ড.tvw"].map(OsString::from)).unwrap();
        assert!(matches!(options.renderer, Some(Renderer::Glow)));
        assert_eq!(options.board, Some(PathBuf::from("নমুনা বোর্ড.tvw")));
    }
}
