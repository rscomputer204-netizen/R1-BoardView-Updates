use super::theme;
use boardviewer::updates::{self, InstallProgress, Release};
use eframe::egui::{self, Context, Ui};
use eframe::egui::{Align, Frame, Layout, Margin, RichText, Stroke, vec2};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CHECK_INTERVAL: Duration = Duration::from_secs(15 * 60);
const ERROR_RETRY: Duration = Duration::from_secs(2 * 60);
const SUCCESS_NOTICE: Duration = Duration::from_secs(2);

enum Event {
    Checked(Result<Release, String>),
    Installed(Result<(), String>),
}

#[derive(Default)]
pub struct UpdateUi {
    open: bool,
    rx: Option<Receiver<Event>>,
    available: Option<Release>,
    status: String,
    next_check: Option<Instant>,
    checking: bool,
    remote_version: Option<String>,
    announced: Option<String>,
    check_failed: bool,
    // Set only after install() has verified the files and committed activation.
    close_at: Option<Instant>,
    install_failed: bool,
    progress: Option<Arc<Mutex<InstallProgress>>>,
}

impl UpdateUi {
    pub fn on_launch(ctx: &Context) -> Self {
        let mut ui = Self::default();
        if !cfg!(test) {
            // Start on construction, not on a click, focus change or first idle timer.
            ui.check(ctx);
        }
        ui
    }

    fn announce_once(&mut self, latest: &str) {
        if updates::version(latest).ok() > updates::version(updates::VERSION).ok()
            && self.announced.as_deref() != Some(latest)
        {
            self.announced = Some(latest.to_owned());
            self.open = true;
        }
    }
    fn wait_until_check(&self, now: Instant) -> Option<Duration> {
        if self.rx.is_some() || self.close_at.is_some() {
            return None;
        }
        Some(
            self.next_check
                .map(|due| due.saturating_duration_since(now))
                .unwrap_or_default(),
        )
    }
    fn task(&mut self, ctx: &Context, job: impl FnOnce() -> Event + Send + 'static) {
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(job());
            wake.request_repaint();
        });
    }

    fn check(&mut self, ctx: &Context) {
        if self.rx.is_some() || self.close_at.is_some() {
            return;
        }
        self.checking = true;
        self.install_failed = false;
        self.check_failed = false;
        self.status = "Checking the signed release channel...".into();
        self.task(ctx, || Event::Checked(updates::check()));
    }

    pub fn tick(&mut self, ctx: &Context) {
        if let Some(deadline) = self.close_at {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint_after(remaining);
            }
            return;
        }
        if !cfg!(test)
            && let Some(wait) = self.wait_until_check(Instant::now())
        {
            if wait.is_zero() {
                self.check(ctx);
            } else {
                ctx.request_repaint_after(wait);
            }
        }
        let Some(rx) = &self.rx else {
            return;
        };
        let event = match rx.try_recv() {
            Ok(e) => e,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                // Also poll while idle; Windows must not require pointer input to show the result.
                ctx.request_repaint_after(Duration::from_millis(200));
                return;
            }
            Err(_) => {
                self.rx = None;
                self.checking = false;
                self.install_failed = self.progress.take().is_some();
                self.check_failed = !self.install_failed;
                self.schedule(ctx, ERROR_RETRY);
                self.status = "Update worker stopped. Please retry.".into();
                return;
            }
        };
        self.rx = None;
        self.checking = false;
        match event {
            Event::Checked(Ok(release)) => {
                self.check_failed = false;
                self.announce_once(&release.manifest.latest_version);
                self.remote_version = Some(release.manifest.latest_version.clone());
                let newer = updates::version(&release.manifest.latest_version).ok()
                    > updates::version(updates::VERSION).ok();
                self.status = if newer {
                    "A verified update is available."
                } else {
                    "No newer release is available. Nothing to download."
                }
                .into();
                self.available = newer.then_some(release);
                self.schedule(ctx, CHECK_INTERVAL);
            }
            Event::Checked(Err(e)) => {
                self.check_failed = true;
                // Keep any already signature-verified offer; its payload is pinned to its commit.
                self.status =
                    format!("Could not refresh the update channel: {e}. Will retry in 2 minutes.");
                self.schedule(ctx, ERROR_RETRY);
            }
            Event::Installed(Ok(())) => {
                self.progress = None;
                self.open = true; // Also show completion when the user chose Hide.
                self.close_at = Some(Instant::now() + SUCCESS_NOTICE);
                ctx.request_repaint();
                ctx.request_repaint_after(SUCCESS_NOTICE);
            }
            Event::Installed(Err(e)) => {
                self.progress = None;
                self.install_failed = true;
                self.status = format!("Update not activated: {e}. The current viewer is unchanged.")
            }
        }
    }

    fn schedule(&mut self, ctx: &Context, delay: Duration) {
        self.next_check = Some(Instant::now() + delay);
        ctx.request_repaint_after(delay);
    }

    /// Deterministic layout preview for the viewer's opt-in native snapshot harness.
    pub fn preview_transfer(&mut self) {
        self.open = true;
        self.close_at = None;
        self.check_failed = false;
        self.install_failed = false;
        self.checking = false;
        self.rx = None;
        self.available = None;
        self.next_check = Some(Instant::now() + CHECK_INTERVAL);
        let [major, minor, patch] = updates::version(updates::VERSION).expect("package version");
        self.remote_version = Some(format!("{major}.{minor}.{}", patch.saturating_add(1)));
        self.progress = Some(Arc::new(Mutex::new(InstallProgress::Downloading {
            received: 16_120_000,
            total: 26_000_000,
        })));
    }

    pub fn button(&mut self, ui: &mut Ui) {
        let caption = if let Some(progress) = &self.progress {
            format!("Updating · {}%", progress.lock().unwrap().percent())
        } else if self.close_at.is_some() {
            "Update successful".to_owned()
        } else if self.checking {
            "Checking for updates...".to_owned()
        } else if self.available.is_some() {
            "Update available".to_owned()
        } else if self.check_failed {
            "Update check failed · will retry".to_owned()
        } else if let Some(version) = &self.remote_version {
            format!("Checked · latest release: {version}")
        } else {
            "Update".to_owned()
        };
        let button = egui::Button::new(caption);
        let button = if self.available.is_some() {
            button.fill(super::theme::TEAL)
        } else {
            button
        };
        if ui
            .add(button)
            .on_hover_text("BoardViewer software updates")
            .clicked()
        {
            self.open = true;
            // A signed offer is already ready to download. Do not disable the
            // install control to re-fetch it when opening the dialog.
            if self.available.is_none() {
                self.check(ui.ctx());
            }
        }
    }

    fn start_install(&mut self, ctx: &Context) {
        let Some(release) = self.available.clone() else {
            return;
        };
        if self.rx.is_some() || self.close_at.is_some() {
            return;
        }
        let latest = Arc::new(Mutex::new(InstallProgress::Preparing));
        self.progress = Some(latest.clone());
        self.install_failed = false;
        self.check_failed = false;
        self.task(ctx, move || {
            // Only the latest byte count is needed. tick() already schedules frames
            // during worker operations; don't enqueue a GUI event for every chunk.
            Event::Installed(updates::install(&release, |p| *latest.lock().unwrap() = p))
        });
    }

    fn meter(ui: &mut Ui, label: &str, percent: u8, size: Option<(u64, u64)>) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(label)
                    .font(theme::semibold(13.0))
                    .color(theme::TEXT),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{percent}%"))
                        .font(theme::bold(16.0))
                        .color(theme::CYAN),
                );
            });
        });
        ui.add_space(3.0);
        ui.add(
            egui::ProgressBar::new(percent as f32 / 100.0)
                .desired_width(ui.available_width())
                .desired_height(7.0)
                .fill(theme::TEAL),
        );
        if let Some((done, total)) = size {
            ui.label(
                RichText::new(format!(
                    "{:.1} / {:.1} MB",
                    done as f64 / 1e6,
                    total as f64 / 1e6
                ))
                .font(theme::regular(11.0))
                .color(theme::MUTED),
            );
        }
    }

    pub fn dialog(&mut self, ctx: &Context) {
        if self.close_at.is_some() {
            egui::Modal::new(egui::Id::new("update-success"))
                .frame(
                    Frame::NONE
                        .fill(theme::DIALOG)
                        .stroke(Stroke::new(1.0, theme::TEAL))
                        .corner_radius(10)
                        .inner_margin(Margin::same(16)),
                )
                .show(ctx, |ui| {
                    ui.set_width(230.0);
                    Self::meter(ui, "Update successful", 100, None);
                    ui.add_space(4.0);
                    ui.label(RichText::new("Closing automatically…").color(theme::MUTED));
                });
            return;
        }
        if !self.open {
            return;
        }
        let progress = self.progress.as_ref().map(|p| *p.lock().unwrap());
        let error = self.install_failed || self.check_failed;
        let title = if progress.is_some() {
            "Updating BoardViewer"
        } else if self.checking {
            "Checking for updates"
        } else if self.install_failed {
            "Update interrupted"
        } else if self.check_failed {
            "Could not check for updates"
        } else if self.available.is_some() {
            "Update available"
        } else {
            "Up to date"
        };
        let modal = egui::Modal::new(egui::Id::new("viewer-software-update"))
            .frame(
                Frame::NONE
                    .fill(theme::DIALOG)
                    .stroke(Stroke::new(1.0, theme::BUTTON_BORDER))
                    .corner_radius(12)
                    .inner_margin(Margin::same(18)),
            )
            .show(ctx, |ui| {
                ui.set_width(350.0);
                ui.label(
                    RichText::new("BOARDVIEWER  /  SOFTWARE UPDATE")
                        .font(theme::semibold(10.0))
                        .color(theme::CYAN),
                );
                ui.add_space(3.0);
                ui.label(
                    RichText::new(title)
                        .font(theme::bold(21.0))
                        .color(theme::TEXT_BRIGHT),
                );
                let version = self
                    .available
                    .as_ref()
                    .map(|r| r.manifest.latest_version.as_str())
                    .or(self.remote_version.as_deref());
                let version_line = match version {
                    Some(v) if self.available.is_some() || progress.is_some() => {
                        format!("v{}  →  v{v}", updates::VERSION)
                    }
                    _ => format!("Installed  ·  v{}", updates::VERSION),
                };
                ui.label(RichText::new(version_line).color(theme::MUTED));
                ui.add_space(9.0);
                if let Some(p) = progress {
                    let (label, size) = match p {
                        InstallProgress::Preparing => ("Preparing files", None),
                        InstallProgress::Downloading { received, total } => {
                            ("Downloading", Some((received, total)))
                        }
                        InstallProgress::Verifying => ("Verifying files", None),
                        InstallProgress::Installing => ("Finishing installation", None),
                    };
                    Self::meter(ui, label, p.percent(), size);
                } else if self.checking {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Checking release channel...");
                    });
                } else if error {
                    ui.label(if self.install_failed {
                        "Your current version is unchanged."
                    } else {
                        "We'll retry automatically."
                    });
                    ui.collapsing("Error details", |ui| {
                        ui.label(&self.status);
                    });
                } else if let Some(r) = &self.available {
                    ui.label(
                        RichText::new("BoardViewer will close after installation.")
                            .color(theme::MUTED),
                    );
                    egui::CollapsingHeader::new("What's new")
                        .id_salt(("release-notes", &r.manifest.latest_version))
                        .default_open(false)
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(110.0)
                                .show(ui, |ui| {
                                    ui.label(&r.manifest.changelog);
                                });
                        });
                }
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(5.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let idle = self.rx.is_none();
                    if progress.is_some() || self.checking {
                        let label = if progress.is_some() { "Hide" } else { "Close" };
                        if theme::outline_button(ui, label).clicked() {
                            self.open = false;
                        }
                    } else {
                        if self.available.is_some() {
                            let label = if self.install_failed {
                                "Retry update"
                            } else {
                                "Update now"
                            };
                            if theme::text_button(ui, label, vec2(112.0, 30.0), true, idle)
                                .clicked()
                            {
                                self.start_install(ctx);
                            }
                        } else if theme::outline_button(ui, "Check again").clicked() {
                            self.check(ctx);
                        }
                        if theme::outline_button(
                            ui,
                            if self.available.is_some() {
                                "Later"
                            } else {
                                "Close"
                            },
                        )
                        .clicked()
                        {
                            self.open = false;
                        }
                    }
                });
            });
        if modal.should_close() {
            self.open = false;
        }
    }
    pub fn is_open(&self) -> bool {
        self.open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_new_version_opens_notice_without_clicking_but_only_once() {
        let mut ui = UpdateUi::default();
        ui.announce_once(updates::VERSION);
        assert!(!ui.open);
        ui.announce_once("99.0.0");
        assert!(ui.open);
        ui.open = false;
        ui.announce_once("99.0.0");
        assert!(!ui.open);
        ui.announce_once("99.0.1");
        assert!(ui.open);
    }

    #[test]
    fn startup_and_idle_checks_do_not_overlap_or_repeat_after_install() {
        let now = Instant::now();
        let mut ui = UpdateUi::default();
        assert_eq!(ui.wait_until_check(now), Some(Duration::ZERO));
        ui.next_check = Some(now + CHECK_INTERVAL);
        assert_eq!(ui.wait_until_check(now), Some(CHECK_INTERVAL));
        assert_eq!(
            ui.wait_until_check(now + CHECK_INTERVAL),
            Some(Duration::ZERO)
        );
        let (_sender, receiver) = channel();
        ui.rx = Some(receiver);
        assert_eq!(ui.wait_until_check(now + CHECK_INTERVAL), None);
        ui.rx = None;
        ui.close_at = Some(now + SUCCESS_NOTICE);
        assert_eq!(ui.wait_until_check(now + CHECK_INTERVAL), None);
    }

    #[test]
    fn offline_check_schedules_short_retry_without_user_action() {
        let (tx, rx) = channel();
        tx.send(Event::Checked(Err("offline".into()))).unwrap();
        let mut ui = UpdateUi {
            rx: Some(rx),
            checking: true,
            ..UpdateUi::default()
        };
        let before = Instant::now();
        ui.tick(&Context::default());
        assert!(ui.rx.is_none() && !ui.checking && ui.close_at.is_none());
        let due = ui.next_check.unwrap();
        assert!(due >= before + ERROR_RETRY && due <= Instant::now() + ERROR_RETRY);
    }

    #[test]
    fn only_success_reports_completion_and_failure_allows_retry() {
        for success in [false, true] {
            let (tx, rx) = channel();
            let mut ui = UpdateUi {
                rx: Some(rx),
                progress: Some(Arc::new(Mutex::new(InstallProgress::Verifying))),
                ..UpdateUi::default()
            };
            tx.send(Event::Installed(if success {
                Ok(())
            } else {
                Err("hash mismatch".into())
            }))
            .unwrap();
            ui.tick(&Context::default());
            assert_eq!(ui.close_at.is_some(), success);
            assert_eq!(ui.install_failed, !success);
            assert!(ui.progress.is_none() && ui.rx.is_none());
        }
    }

    #[test]
    fn successful_install_shows_notice_then_closes_root_even_if_download_was_hidden() {
        let ctx = Context::default();
        theme::apply(&ctx);
        let (tx, rx) = channel();
        let mut ui = UpdateUi {
            rx: Some(rx),
            open: false,
            ..Default::default()
        };
        let frame = |ui: &mut UpdateUi| {
            ctx.run_ui(Default::default(), |_| {
                ui.tick(&ctx);
                ui.dialog(&ctx);
            })
        };
        let closes_viewer = |out: &egui::FullOutput| {
            out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|cmd| matches!(cmd, egui::ViewportCommand::Close))
        };
        // There is no shutdown while files are being verified or on a failed install.
        assert!(!closes_viewer(&frame(&mut ui)));
        tx.send(Event::Installed(Err("verification failed".into())))
            .unwrap();
        assert!(!closes_viewer(&frame(&mut ui)));
        assert!(ui.close_at.is_none());

        let (tx, rx) = channel();
        ui.rx = Some(rx);
        tx.send(Event::Installed(Ok(()))).unwrap();
        let before = Instant::now();
        assert!(!closes_viewer(&frame(&mut ui)));
        assert!(ui.open);
        assert!(ui.close_at.unwrap() >= before + SUCCESS_NOTICE);
        // Advance the deadline without sleeping and without user input.
        ui.close_at = Some(Instant::now());
        assert!(closes_viewer(&frame(&mut ui)));
    }
}
