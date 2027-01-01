mod dialogs;
mod quick_switch;
mod theme;
mod timeline;
#[cfg(windows)]
mod updates;

use eframe::egui::{self, Key, RichText};
use iracing_shot_planner::{
    backend::{Command, Driver, Search, Snapshot, Speed},
    domain::{
        CameraOrder, DriverFocus, Event, Frame, Group, Interval, MAX_FRAME, Node, Project,
        Recorder, Settings, Target,
    },
    storage::{self, StorageError},
    worker::{Intent, Status, Worker},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::Duration,
};

use theme::*;

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Sequence,
    Groups,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Navigate {
    #[default]
    Lap,
    Incident,
    Session,
    Driver,
    Event,
}

impl Navigate {
    fn label(self) -> &'static str {
        match self {
            Self::Lap => "Lap",
            Self::Incident => "Incident",
            Self::Session => "Session",
            Self::Driver => "Driver",
            Self::Event => "Event",
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum FileTask {
    Open,
    Import,
    SaveAs,
}

struct FileDialog {
    task: FileTask,
    #[cfg(not(windows))]
    path: String,
    #[cfg(not(windows))]
    overwrite: bool,
    #[cfg(not(windows))]
    title: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NodeKind {
    Cut,
    Jump,
    StartRecording,
    StopRecording,
}

impl NodeKind {
    const JUMP_LABEL: &str = "Jump to Next Sequence Action";

    fn label(self) -> &'static str {
        match self {
            Self::Cut => "Camera cut",
            Self::Jump => Self::JUMP_LABEL,
            Self::StartRecording => "Start Recording",
            Self::StopRecording => "Stop Recording",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct NodeDraft {
    source: Option<Frame>,
    frame: Frame,
    enabled: bool,
    kind: NodeKind,
    car: Option<DriverFocus>,
    target: Target,
}

#[derive(Clone)]
struct GroupDraft {
    source: Option<String>,
    name: String,
    cameras: Vec<String>,
    interval: Interval,
    other_interval: Interval,
    order: CameraOrder,
    switch_delay: bool,
}

pub struct Planner {
    worker: Worker,
    root: PathBuf,
    settings: Settings,
    project: Project,
    camera_library: BTreeMap<String, Group>,
    project_path: Option<PathBuf>,
    autosave: bool,
    status: Status,
    dirty: bool,
    seen_session: Option<u64>,
    live_seen: bool,
    tab: Tab,
    node: Option<NodeDraft>,
    group: Option<GroupDraft>,
    file: Option<FileDialog>,
    settings_edit: Option<Settings>,
    shortcut_capture: Option<bool>,
    shortcut_entry: Option<(bool, String)>,
    obs_test_id: u64,
    seek: Option<Frame>,
    navigate: Navigate,
    obs_test_pending: bool,
    reveal_obs_password: bool,
    notice: Option<String>,
    error: Option<String>,
    confirmation: Option<&'static str>,
    close_after: bool,
    close_after_save: bool,
    #[cfg(windows)]
    update_panel: updates::UpdatePanel,
}

impl Planner {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        root: PathBuf,
        settings: Settings,
        demo: bool,
        notice: Option<String>,
    ) -> std::io::Result<Self> {
        theme::install(&cc.egui_ctx);
        let (camera_library, library_error) =
            match storage::edit_camera_library(&root, |_| Ok(false)) {
                Ok(library) => (library.groups, None),
                Err(error) => (
                    BTreeMap::new(),
                    Some(format!("Opening camera groups: {error}")),
                ),
            };
        let mut state = Self {
            worker: Worker::spawn(demo)?,
            root,
            settings,
            project: Project {
                groups: camera_library.clone(),
                ..Project::default()
            },
            camera_library,
            project_path: None,
            autosave: false,
            status: Status {
                demo,
                ..Default::default()
            },
            dirty: false,
            seen_session: None,
            live_seen: false,
            tab: Tab::Sequence,
            node: None,
            group: None,
            file: None,
            settings_edit: None,
            shortcut_capture: None,
            shortcut_entry: None,
            obs_test_id: 0,
            seek: None,
            navigate: Navigate::Lap,
            obs_test_pending: false,
            reveal_obs_password: false,
            notice,
            error: library_error,
            confirmation: None,
            close_after: false,
            close_after_save: false,
            #[cfg(windows)]
            update_panel: updates::UpdatePanel::default(),
        };
        if demo {
            state.open_demo();
        }
        Ok(state)
    }

    fn open_demo(&mut self) {
        let path = self.root.join("demo.shotplan.json");
        self.use_default_path(path, Project::demo());
    }

    fn use_default_path(&mut self, path: PathBuf, blank: Project) {
        match storage::load_project(&path) {
            Ok(project) => self.replace_loaded_project(project, Some(path), true),
            Err(StorageError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                self.replace_project(blank, Some(path), true);
            }
            Err(error) => {
                self.replace_project(blank, None, false);
                self.error = Some(format!("Could not open {}: {error}", path.display()));
            }
        }
    }

    fn replace_loaded_project(&mut self, project: Project, path: Option<PathBuf>, autosave: bool) {
        let result = storage::edit_camera_library(&self.root, |library| {
            Ok(library.remember(&project.groups))
        });
        match result {
            Ok(library) => self.camera_library = library.groups,
            Err(error) => self.error = Some(format!("Opening camera groups: {error}")),
        }
        self.replace_project(project, path, autosave);
    }

    fn replace_project(&mut self, mut project: Project, path: Option<PathBuf>, autosave: bool) {
        for (name, group) in &self.camera_library {
            project
                .groups
                .entry(name.clone())
                .or_insert_with(|| group.clone());
        }
        self.project = project;
        self.project_path = path;
        self.autosave = autosave;
        self.dirty = false;
        self.node = None;
        self.group = None;
        self.sync_preview();
    }

    fn receive_status(&mut self) {
        let status = self.worker.status();
        let changed_source = status.demo != self.status.demo;
        self.status = status;
        if changed_source {
            self.seen_session = None;
            self.live_seen = false;
        }
        self.live_seen |= !self.status.demo && self.status.snapshot.is_some();
        if changed_source && self.status.demo && !self.dirty {
            self.open_demo();
        }
        if self.status.demo || self.dirty || self.node_has_changes() {
            return;
        }
        let Some(snap) = &self.status.snapshot else {
            return;
        };
        let session = &snap.session;
        if session.replay
            && session.id.is_some()
            && session.id != self.seen_session
            && let Some(id) = session.id
        {
            self.seen_session = Some(id);
            if self.project.session_id != Some(id) {
                let stem = storage::suggested_project_stem(
                    &session.name,
                    snap.project_car_model().unwrap_or_default(),
                );
                let blank = Project {
                    title: stem.clone(),
                    session_id: Some(id),
                    ..Default::default()
                };
                match storage::session_path(&self.root, id, &stem) {
                    Ok(path) => self.use_default_path(path, blank),
                    Err(error) => {
                        self.replace_project(blank, None, false);
                        self.error = Some(format!("Finding the saved replay project: {error}"));
                    }
                }
            }
        }
    }

    fn send(&mut self, intent: Intent) {
        self.error = None;
        if let Err(error) = self.worker.send(intent) {
            self.error = Some(error);
        }
    }

    fn transport(&mut self, command: Command) {
        self.send(Intent::Transport(command));
    }

    fn run_sequence(&mut self, record: bool) {
        self.send(Intent::Start {
            project: self.project.clone(),
            settings: self.settings.clone(),
            record,
        });
    }

    fn frame(&self) -> Frame {
        self.status.snapshot.as_ref().map_or(0, |snap| snap.frame)
    }

    fn replay_ready(&self) -> bool {
        self.replay_snapshot().is_some()
    }

    fn playback_active(&self) -> bool {
        self.status.running
            || self
                .status
                .snapshot
                .as_ref()
                .is_some_and(|snap| snap.speed.value != 0)
    }

    fn can_run_with_recording(&self) -> bool {
        self.replay_ready()
            && !self.status.waiting
            && !self.playback_active()
            && self.status.recording.is_none()
            && self.settings.recorder != Recorder::None
    }

    fn replay_snapshot(&self) -> Option<&Snapshot> {
        self.status
            .snapshot
            .as_ref()
            .filter(|snap| snap.session.replay)
    }

    fn current_camera(&self) -> Option<String> {
        let snap = self.status.snapshot.as_ref()?;
        snap.session
            .cameras
            .iter()
            .find(|camera| Some(camera.number) == snap.camera)
            .or_else(|| snap.session.cameras.first())
            .map(|camera| camera.name.clone())
    }

    fn sync_preview(&mut self) {
        if let Err(error) = self.worker.send(Intent::SetPreview {
            project: self.project.clone(),
            settings: self.settings.clone(),
        }) {
            self.error = Some(error);
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        if self.autosave
            && let Some(path) = self.project_path.clone()
        {
            self.save(path);
        }
        self.sync_preview();
    }

    fn save(&mut self, path: PathBuf) -> bool {
        // Embed referenced definitions so portable saves still open on another machine.
        let mut portable = self.project.clone();
        let used: BTreeSet<_> = portable
            .nodes
            .values()
            .filter_map(|node| match &node.event {
                Event::Cut {
                    target: Target::Group(name),
                    ..
                } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        portable
            .groups
            .retain(|name, _| used.contains(name.as_str()));
        match storage::save_project(&path, &portable) {
            Ok(()) => {
                self.project_path = Some(path);
                self.dirty = false;
                self.error = None;
                self.notice = Some("Project saved".into());
                true
            }
            Err(error) => {
                self.error = Some(format!("Saving {}: {error}", path.display()));
                false
            }
        }
    }

    fn seek(&mut self, frame: Frame) {
        if frame > MAX_FRAME {
            self.error = Some("Frame exceeds the supported range".into());
        } else {
            self.send(Intent::PreviewNode { frame, cut: None });
            self.seek = None;
        }
    }

    fn change_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.shortcut_capture = None;
            self.reveal_obs_password = false;
            self.tab = tab;
        }
        if tab == Tab::Settings && self.settings_edit.is_none() {
            self.settings_edit = Some(self.settings.clone());
        }
    }

    fn heading(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.menu_button("File", |ui| {
                for (label, action) in [("New project", "new"), ("Open project…", "open")] {
                    if ui.button(label).clicked() {
                        self.file_action_or_error(action);
                        ui.close();
                    }
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("Save").shortcut_text("Ctrl+S"))
                    .clicked()
                {
                    self.save_current();
                    ui.close();
                }
                if ui
                    .add(egui::Button::new("Save as…").shortcut_text("Ctrl+Shift+S"))
                    .clicked()
                {
                    self.open_file(FileTask::SaveAs);
                    ui.close();
                }
                ui.separator();
                if ui.button("Import legacy timeline…").clicked() {
                    self.file_action_or_error("import");
                    ui.close();
                }
                #[cfg(windows)]
                {
                    ui.separator();
                    if ui.button("Updates…").clicked() {
                        self.update_panel.open = true;
                        ui.close();
                    }
                }
            });
            ui.separator();
            let marker = if self.dirty { " *" } else { "" };
            ui.add(
                egui::Label::new(RichText::new(format!("{}{marker}", self.project.title)).strong())
                    .truncate(),
            )
            .on_hover_text(&self.project.title);
            let snap = self.status.snapshot.as_ref();
            let (state, tint) = match snap {
                _ if self.status.demo => ("Demo mode", FOCUS),
                Some(snap) if !snap.session.replay => ("Live session", WARN),
                Some(_) => ("Connected · Saved replay", OK),
                None if self.live_seen => ("Not connected", WARN),
                None => ("Waiting for saved replay", WARN),
            };
            badge(ui, state, tint);
            if let Some(snap) = snap
                && !self.status.demo
            {
                ui.label(RichText::new(&snap.session.name).color(MUTED));
            }
            if cfg!(windows)
                && (self.status.demo || !self.replay_ready())
                && ui
                    .themed_widget(
                        self.status.recording.is_none(),
                        egui::Button::new(if self.status.demo {
                            "Connect to iRacing"
                        } else {
                            "Use demo replay"
                        }),
                    )
                    .clicked()
            {
                if self.dirty || self.node_has_changes() {
                    self.error =
                        Some("Save or discard your edits before switching replay sources".into());
                } else {
                    self.send(Intent::Connect {
                        demo: !self.status.demo,
                    });
                }
            }
        });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for (tab, label) in [
                (Tab::Sequence, "Sequence"),
                (Tab::Groups, "Camera Groups"),
                (Tab::Settings, "Settings"),
            ] {
                let available =
                    tab != Tab::Settings || !self.status.running && self.status.recording.is_none();
                if tab_button(ui, label, self.tab == tab, available).clicked() {
                    self.change_tab(tab);
                }
            }
        });
    }

    fn footer(&self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let playing = self
                .status
                .snapshot
                .as_ref()
                .is_some_and(|snap| snap.speed.value != 0);
            let (state, tint) = if self.status.waiting {
                ("Waiting for replay seek", WARN)
            } else if self.status.running {
                ("Sequence running", FOCUS)
            } else if playing {
                ("Playing", FOCUS)
            } else if self.replay_ready() {
                ("Paused", MUTED)
            } else {
                ("Offline editing", MUTED)
            };
            badge(ui, state, tint);
            if self.status.snapshot.is_some() {
                ui.monospace(format!("Frame {}", self.frame()));
            }
            if let Some(recording) = self.status.recording {
                let (label, tint) = match recording {
                    "OBS recording" => ("OBS · Recording confirmed", OK),
                    "ShadowPlay recording requested" => {
                        ("ShadowPlay · Shortcut sent, unconfirmed", WARN)
                    }
                    "iRacing recording shortcut sent" => {
                        ("iRacing · Shortcut sent, unconfirmed", WARN)
                    }
                    "iRacing recording" => ("iRacing · Recording confirmed", OK),
                    _ => (recording, WARN),
                };
                badge(ui, label, tint);
            }
            if let Some((group, member)) = &self.status.rotation {
                badge(ui, &self.rotation_label(group, *member), FOCUS);
            }
            if let Some(error) = self.error.as_ref().or(self.status.error.as_ref()) {
                ui.colored_label(ERROR, error);
            } else if self
                .status
                .screenshot_requested
                .is_some_and(|sent| sent.elapsed() < Duration::from_secs(4))
            {
                ui.colored_label(
                    MUTED,
                    if self.status.demo {
                        "Simulated screenshot request"
                    } else {
                        "Screenshot request sent to iRacing"
                    },
                );
            } else if let Some(notice) = &self.notice {
                ui.colored_label(MUTED, notice);
            }
        });
    }

    fn rotation_label(&self, group: &str, member: usize) -> String {
        let mut label = self
            .project
            .groups
            .get(group)
            .and_then(|entry| entry.cameras.get(member).map(|camera| (entry, camera)))
            .map_or_else(
                || format!("{group} · Camera {}", member + 1),
                |(entry, camera)| {
                    format!(
                        "{group} · {camera} ({} of {})",
                        member + 1,
                        entry.cameras.len()
                    )
                },
            );
        if self.status.rotation_delayed {
            label.push_str(" · Switch Delayed");
        }
        label
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if self.tab == Tab::Settings || self.file.is_some() || self.confirmation.is_some() {
            return;
        }
        if ctx.input_mut(|input| {
            input.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::S)
        }) {
            self.open_file(FileTask::SaveAs);
        } else if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::S)) {
            self.save_current();
        }
        if ctx.wants_keyboard_input() || !self.replay_ready() {
            return;
        }
        ctx.input(|input| {
            if self.can_run_with_recording()
                && input.focused
                && input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key {
                            key: Key::F2,
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                            ..
                        }
                    )
                })
            {
                self.run_sequence(true);
                return;
            }
            if input.key_pressed(Key::Space) {
                if self.playback_active() {
                    self.send(Intent::Stop);
                } else {
                    self.run_sequence(false);
                }
            }
            for (key, increment) in [(Key::ArrowLeft, -1), (Key::ArrowRight, 1)] {
                if input.key_pressed(key) {
                    let next = self.frame().saturating_add_signed(increment);
                    self.seek(next);
                }
            }
        });
    }
}

impl eframe::App for Planner {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive_status();
        self.keyboard(ctx);
        let close_requested = ctx.input(|input| input.viewport().close_requested());
        if close_requested && (self.dirty || self.node_has_changes()) && !self.close_after {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.close_after_save {
                self.confirmation = Some("close");
            }
        }

        egui::TopBottomPanel::top("menu")
            .frame(panel_frame(SURFACE, HEADER_MARGIN))
            .show(ctx, |ui| self.heading(ui));
        egui::TopBottomPanel::bottom("status")
            .frame(panel_frame(SURFACE, STATUS_MARGIN))
            .show(ctx, |ui| self.footer(ui));
        if self.tab == Tab::Sequence {
            egui::TopBottomPanel::bottom("replay transport")
                .frame(panel_frame(BACKGROUND, TRANSPORT_MARGIN))
                .show(ctx, |ui| self.transport_bar(ui));
        }
        egui::CentralPanel::default()
            .frame(panel_frame(BACKGROUND, WORKSPACE_MARGIN))
            .show(ctx, |ui| match self.tab {
                Tab::Sequence => self.sequence(ui),
                Tab::Groups => {
                    egui::ScrollArea::vertical()
                        .id_salt("camera groups workspace")
                        .show(ui, |ui| self.groups(ui));
                }
                Tab::Settings => {
                    egui::ScrollArea::vertical()
                        .id_salt("settings workspace")
                        .show(ui, |ui| self.settings_page(ui));
                }
            });

        #[cfg(windows)]
        if self
            .update_panel
            .show(ctx, !self.status.running && self.status.recording.is_none())
        {
            if self.dirty || self.node_has_changes() {
                self.confirmation = Some("close");
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        #[cfg(windows)]
        self.file_dialog_windows(ctx, _frame);
        #[cfg(not(windows))]
        self.file_dialog(ctx);
        self.confirmation_dialog(ctx);
        if let Some(rect) = ctx.input(|input| input.viewport().inner_rect)
            && rect.width() >= 570.0
            && rect.height() >= 460.0
        {
            self.settings.window_size = [rect.width(), rect.height()];
        }
        ctx.request_repaint_after(Duration::from_millis(if self.status.running {
            33
        } else {
            125
        }));
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        // Preserve a settings file that failed to load until the user explicitly saves Settings.
        let path = self.root.join("settings.json");
        if let Ok(mut persisted) = storage::load_settings(&path) {
            persisted.window_size = self.settings.window_size;
            if let Err(error) = storage::save_settings(&path, &persisted) {
                log::warn!("Saving window size: {error}");
            }
        } else if !path.exists()
            && let Err(error) = storage::save_settings(&path, &self.settings)
        {
            log::warn!("Saving settings: {error}");
        }
    }
}

fn time_code(frame: Frame) -> String {
    let fps = iracing_shot_planner::domain::REPLAY_FPS;
    let seconds = frame / fps;
    format!(
        "{:02}:{:02}:{:02}.{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        frame % fps
    )
}

fn driver_label(snap: Option<&Snapshot>, focus: DriverFocus) -> String {
    let DriverFocus::Car(car) = focus else {
        return focus.label().into();
    };
    snap.and_then(|snap| {
        snap.session
            .drivers
            .iter()
            .find(|driver| driver.raw_number == car)
    })
    .map_or_else(
        || format!("Car {car}"),
        |d| format!("#{}  {}", d.number, d.name),
    )
}

fn sorted_drivers(snap: &Snapshot, sort_by_position: bool, show_inactive: bool) -> Vec<&Driver> {
    let mut drivers: Vec<_> = snap
        .session
        .drivers
        .iter()
        .filter(|driver| {
            show_inactive || Some(driver.index) == snap.car || snap.driver_active(driver.index)
        })
        .collect();
    drivers.sort_by_key(|driver| {
        let position = snap.positions.get(driver.index).copied().unwrap_or(0);
        (
            if sort_by_position && position > 0 {
                position
            } else {
                i32::MAX
            },
            driver.raw_number,
        )
    });
    drivers
}
