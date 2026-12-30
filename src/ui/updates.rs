use super::theme::{ERROR, MUTED, OK, ThemeUi, primary};
use crate::updates::{RELEASES_URL, Update};
use eframe::egui;
use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver, TryRecvError},
};

#[derive(Default)]
pub(super) struct UpdatePanel {
    pub(super) open: bool,
    pending: Option<Receiver<Result<Update, String>>>,
    result: Option<Result<Update, String>>,
    folder_error: Option<String>,
}

impl UpdatePanel {
    pub(super) fn show(&mut self, ctx: &egui::Context, can_exit: bool) -> bool {
        if let Some(pending) = &self.pending {
            let finished = match pending.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => {
                    Some(Err("The update check ended unexpectedly.".into()))
                }
                Err(TryRecvError::Empty) => None,
            };
            if let Some(result) = finished {
                self.pending = None;
                self.result = Some(result);
            }
        }
        if !self.open {
            return false;
        }

        let mut open = self.open;
        let mut exit = false;
        egui::Window::new("Shot Planner updates")
            .open(&mut open)
            .resizable(false)
            .default_width(360.0)
            .show(ctx, |ui| {
                ui.label(format!("Installed version {}", env!("CARGO_PKG_VERSION")));
                ui.colored_label(MUTED, "Checking GitHub Releases also downloads and verifies the Windows x64 installer when a newer stable release is available.");
                if primary(ui, "Check for updates", self.pending.is_none()).clicked() {
                    self.start(ctx.clone());
                }
                ui.separator();
                if self.pending.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Checking and downloading if an update is available…");
                    });
                }
                match self.result.as_ref() {
                    Some(Ok(Update::NoStableRelease)) => {
                        ui.label("GitHub has no published stable release yet.");
                    }
                    Some(Ok(Update::Current)) => {
                        ui.colored_label(OK, "You're up to date.");
                    }
                    Some(Ok(Update::Available { version, download })) => {
                        ui.label(format!("Version {version} is available."));
                        ui.hyperlink_to("Release notes", format!("{RELEASES_URL}/tag/v{version}"));
                        match download {
                            Ok(path) => {
                                ui.colored_label(OK, "Installer downloaded and verified.");
                                ui.label("Open its folder and close Shot Planner, then run Setup.");
                                if ui.themed_widget(can_exit, egui::Button::new("Open folder and exit"))
                                    .on_disabled_hover_text("Stop the sequence and recording before exiting.")
                                    .on_hover_text(path.display().to_string())
                                    .clicked()
                                {
                                    match open_installer_folder(path) {
                                        Ok(()) => exit = true,
                                        Err(error) => self.folder_error = Some(format!("Could not open Downloads. {error}")),
                                    }
                                }
                                if let Some(error) = &self.folder_error {
                                    ui.colored_label(ERROR, error);
                                    ui.label(path.display().to_string());
                                }
                            }
                            Err(error) => {
                                ui.colored_label(ERROR, error);
                            }
                        }
                    }
                    Some(Err(error)) => {
                        ui.colored_label(ERROR, error);
                    }
                    None => {}
                }
                ui.hyperlink_to("All releases", RELEASES_URL);
            });
        self.open = open;
        exit
    }

    fn start(&mut self, ctx: egui::Context) {
        let (send, receive) = mpsc::channel();
        self.result = None;
        self.folder_error = None;
        match std::thread::Builder::new()
            .name("update check".into())
            .spawn(move || {
                let _ = send.send(crate::updates::check_and_download());
                ctx.request_repaint();
            }) {
            Ok(_) => self.pending = Some(receive),
            Err(error) => {
                self.result = Some(Err(format!("Could not start the update check. {error}")))
            }
        }
    }
}

fn open_installer_folder(path: &Path) -> io::Result<()> {
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::other("Installer folder missing"))?;
    let windows = std::env::var_os("SystemRoot")
        .ok_or_else(|| io::Error::other("Windows directory missing"))?;
    Command::new(PathBuf::from(windows).join("explorer.exe"))
        .arg(folder)
        .spawn()?;
    Ok(())
}
