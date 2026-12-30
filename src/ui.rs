mod dialogs;
mod timeline;

use eframe::egui::{self, Color32, Key, RichText};
use iracing_shot_planner::{
    backend::{Command, Search, Snapshot, Speed},
    domain::{
        CameraOrder, DriverFocus, Event, Frame, Group, Interval, MAX_FRAME, Node, Project,
        Settings, Target,
    },
    storage::{self, StorageError},
    worker::{Intent, Status, Worker},
};
use std::{path::PathBuf, time::Duration};

const BACKGROUND: Color32 = Color32::from_rgb(16, 24, 39);
const PANEL: Color32 = Color32::from_rgb(25, 38, 58);
const SURFACE: Color32 = Color32::from_rgb(32, 49, 72);
const LINE: Color32 = Color32::from_rgb(52, 68, 92);
const TEXT: Color32 = Color32::from_rgb(243, 246, 251);
const MUTED: Color32 = Color32::from_rgb(170, 184, 205);
const AMBER: Color32 = Color32::from_rgb(247, 189, 96);
const BLUE: Color32 = Color32::from_rgb(119, 171, 255);
const GREEN: Color32 = Color32::from_rgb(102, 213, 145);
const DANGER: Color32 = Color32::from_rgb(255, 126, 143);

const ACCENT: Color32 = Color32::from_rgb(41, 103, 219);
const SELECTED: Color32 = Color32::from_rgb(30, 75, 149);
const RECORD: Color32 = Color32::from_rgb(180, 35, 57);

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
    path: String,
    overwrite: bool,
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
    car: DriverFocus,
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
}

pub struct Planner {
    worker: Worker,
    root: PathBuf,
    settings: Settings,
    project: Project,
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
}

impl Planner {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        root: PathBuf,
        settings: Settings,
        demo: bool,
        notice: Option<String>,
    ) -> std::io::Result<Self> {
        configure_style(&cc.egui_ctx);
        let mut state = Self {
            worker: Worker::spawn(demo)?,
            root,
            settings,
            project: Project::default(),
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
            error: None,
            confirmation: None,
            close_after: false,
            close_after_save: false,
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
            Ok(project) => self.replace_project(project, Some(path), true),
            Err(StorageError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                self.replace_project(blank, Some(path), true);
            }
            Err(error) => {
                self.replace_project(blank, None, false);
                self.error = Some(format!("Could not open {}: {error}", path.display()));
            }
        }
    }

    fn replace_project(&mut self, project: Project, path: Option<PathBuf>, autosave: bool) {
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
        let Some(session) = self.status.snapshot.as_ref().map(|snap| &snap.session) else {
            return;
        };
        if session.replay
            && session.id.is_some()
            && session.id != self.seen_session
            && let Some(id) = session.id
        {
            self.seen_session = Some(id);
            if self.project.session_id != Some(id) {
                let blank = Project {
                    title: session.name.clone(),
                    session_id: Some(id),
                    ..Default::default()
                };
                self.use_default_path(storage::session_path(&self.root, id), blank);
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
        self.status
            .snapshot
            .as_ref()
            .is_some_and(|snap| snap.session.replay)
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

    fn current_car(&self) -> Option<u16> {
        let snap = self.status.snapshot.as_ref()?;
        snap.session
            .drivers
            .iter()
            .find(|driver| Some(driver.index) == snap.car)
            .or_else(|| snap.session.drivers.first())
            .map(|driver| driver.raw_number)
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
        match storage::save_project(&path, &self.project) {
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
                _ if self.status.demo => ("Demo mode", BLUE),
                Some(snap) if !snap.session.replay => ("Live session", AMBER),
                Some(_) => ("Connected · Saved replay", GREEN),
                None if self.live_seen => ("Not connected", AMBER),
                None => ("Waiting for saved replay", AMBER),
            };
            badge(ui, state, tint);
            if let Some(snap) = snap
                && !self.status.demo
            {
                ui.label(RichText::new(&snap.session.name).color(MUTED));
            }
            if cfg!(windows)
                && ui
                    .add_enabled(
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
                let button = egui::Button::selectable(self.tab == tab, label);
                if ui.add_enabled(available, button).clicked() {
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
                ("Waiting for replay seek", AMBER)
            } else if self.status.running {
                ("Sequence running", BLUE)
            } else if playing {
                ("Playing", BLUE)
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
                    "OBS recording" => ("OBS · Recording confirmed", GREEN),
                    "ShadowPlay recording requested" => {
                        ("ShadowPlay · Shortcut sent, unconfirmed", AMBER)
                    }
                    "iRacing recording shortcut sent" => {
                        ("iRacing · Shortcut sent, unconfirmed", AMBER)
                    }
                    "iRacing recording" => ("iRacing · Recording confirmed", GREEN),
                    _ => (recording, AMBER),
                };
                badge(ui, label, tint);
            }
            if let Some((group, member)) = &self.status.rotation {
                badge(ui, &self.rotation_label(group, *member), BLUE);
            }
            if let Some(error) = self.error.as_ref().or(self.status.error.as_ref()) {
                ui.colored_label(DANGER, error);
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
        self.project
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
            )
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
            if input.key_pressed(Key::Space) {
                if self.status.running
                    || self
                        .status
                        .snapshot
                        .as_ref()
                        .is_some_and(|snap| snap.speed.value != 0)
                {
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
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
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
            .frame(panel_frame(PANEL, 8))
            .show(ctx, |ui| self.heading(ui));
        egui::TopBottomPanel::bottom("status")
            .frame(panel_frame(PANEL, 6))
            .show(ctx, |ui| self.footer(ui));
        if self.tab == Tab::Sequence {
            egui::TopBottomPanel::bottom("replay transport")
                .frame(panel_frame(BACKGROUND, 0).inner_margin(egui::Margin::symmetric(10, 5)))
                .show(ctx, |ui| self.transport_bar(ui));
        }
        egui::CentralPanel::default()
            .frame(panel_frame(BACKGROUND, 10))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("workspace", self.tab as u8))
                    .show(ui, |ui| match self.tab {
                        Tab::Sequence => self.sequence(ui),
                        Tab::Groups => self.groups(ui),
                        Tab::Settings => self.settings_page(ui),
                    });
            });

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

fn panel_frame(color: Color32, margin: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(color)
        .inner_margin(egui::Margin::same(margin))
}

fn card(color: Color32, margin: i8) -> egui::Frame {
    panel_frame(color, margin)
        .corner_radius(4)
        .stroke(egui::Stroke::new(1.0, LINE))
}

fn configure_style(ctx: &egui::Context) {
    let mut visual = egui::Visuals::dark();
    visual.panel_fill = BACKGROUND;
    visual.window_fill = PANEL;
    visual.extreme_bg_color = BACKGROUND;
    visual.faint_bg_color = SURFACE;
    visual.override_text_color = Some(TEXT);
    visual.widgets.inactive.weak_bg_fill = SURFACE;
    visual.widgets.inactive.bg_fill = SURFACE;
    visual.widgets.hovered.weak_bg_fill = Color32::from_rgb(44, 65, 95);
    visual.widgets.hovered.bg_fill = visual.widgets.hovered.weak_bg_fill;
    visual.widgets.hovered.fg_stroke.color = TEXT;
    visual.widgets.active.fg_stroke.color = TEXT;
    visual.widgets.active.bg_stroke = egui::Stroke::new(1.0, BLUE);
    visual.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, LINE);
    visual.widgets.inactive.fg_stroke.color = TEXT;
    visual.widgets.open.bg_fill = SURFACE;
    visual.widgets.open.bg_stroke = egui::Stroke::new(1.0, LINE);
    visual.selection.bg_fill = SELECTED;
    visual.selection.stroke = egui::Stroke::new(1.0, BLUE);
    ctx.set_visuals(visual);
    ctx.style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
        style.spacing.interact_size.y = 27.0;
        for widget in [
            &mut style.visuals.widgets.inactive,
            &mut style.visuals.widgets.hovered,
            &mut style.visuals.widgets.active,
            &mut style.visuals.widgets.open,
        ] {
            widget.corner_radius = 4.into();
        }
    });
}

fn primary(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).strong().color(TEXT)).fill(ACCENT)
}

fn badge(ui: &mut egui::Ui, label: &str, tint: Color32) {
    egui::Frame::new()
        .fill(tint.gamma_multiply(0.10))
        .stroke(egui::Stroke::new(1.0, tint.gamma_multiply(0.55)))
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(label).small().strong().color(tint));
        });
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
