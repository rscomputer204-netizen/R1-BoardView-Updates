use boardviewer::updates::{self, Release};
use eframe::egui::{self, Context, Ui};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const CHECK_INTERVAL: Duration = Duration::from_secs(15 * 60);
const ERROR_RETRY: Duration = Duration::from_secs(2 * 60);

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
    staged: bool,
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
        if self.rx.is_some() || self.staged {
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
        if self.rx.is_some() || self.staged {
            return;
        }
        self.checking = true;
        self.check_failed = false;
        self.status = "Checking the signed release channel...".into();
        self.task(ctx, || Event::Checked(updates::check()));
    }

    pub fn tick(&mut self, ctx: &Context) {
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
                self.check_failed = true;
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
                self.staged = true;
                self.status = "Update verified and installed. Close BoardViewer and reopen it from your usual shortcut.".into();
            }
            Event::Installed(Err(e)) => {
                self.status = format!("Update not activated: {e}. The current viewer is unchanged.")
            }
        }
    }

    fn schedule(&mut self, ctx: &Context, delay: Duration) {
        self.next_check = Some(Instant::now() + delay);
        ctx.request_repaint_after(delay);
    }

    pub fn button(&mut self, ui: &mut Ui) {
        let caption = if self.staged {
            "Update ready".to_owned()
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

    pub fn dialog(&mut self, ctx: &Context) {
        if !self.open {
            return;
        }
        let modal = egui::Modal::new(egui::Id::new("viewer-software-update")).show(ctx, |ui| {
            ui.set_max_width(475.0);
            ui.heading("BoardViewer Update");
            ui.label(format!("Installed version: {}", updates::VERSION));
            if let Some(version) = &self.remote_version {
                ui.label(format!("Latest verified release: {version}"));
            }
            ui.label(&self.status);
            if self.rx.is_some() {
                ui.spinner();
            }
            if let Some(release) = &self.available {
                ui.separator();
                ui.strong(format!(
                    "Version {} · {}",
                    release.manifest.latest_version, release.manifest.release_date
                ));
                egui::ScrollArea::vertical()
                    .max_height(180.0)
                    .show(ui, |ui| {
                        ui.label(&release.manifest.changelog);
                    });
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        self.rx.is_none() && !self.staged,
                        egui::Button::new("Check again"),
                    )
                    .clicked()
                {
                    self.check(ctx);
                }
                if !self.staged
                    && self.available.is_some()
                    && ui
                        .add_enabled(self.rx.is_none(), egui::Button::new("Download & install"))
                        .clicked()
                {
                    let release = self.available.clone().unwrap();
                    self.status = "Downloading and verifying release files...".into();
                    self.task(ctx, move || Event::Installed(updates::install(&release)));
                }
                if ui.button("Close").clicked() {
                    self.open = false;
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
        ui.staged = true;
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
        assert!(ui.rx.is_none() && !ui.checking && !ui.staged);
        let due = ui.next_check.unwrap();
        assert!(due >= before + ERROR_RETRY && due <= Instant::now() + ERROR_RETRY);
    }
}
