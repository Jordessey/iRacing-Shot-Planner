mod dialogs;
mod timeline;

use eframe::egui::{self, Color32, Key, RichText};
use iracing_shot_planner::{
    backend::{Command, Search, Snapshot, Speed},
    domain::{
        CameraOrder, Event, Frame, Group, Interval, MAX_FRAME, Node, Project, Settings, Target,
    },
    storage::{self, StorageError},
    worker::{Intent, Status, Worker},
};
use std::{path::PathBuf, time::Duration};

const BACKGROUND: Color32 = Color32::from_rgb(17, 18, 20);
const PANEL: Color32 = Color32::from_rgb(24, 26, 29);
const SURFACE: Color32 = Color32::from_rgb(32, 35, 39);
const LINE: Color32 = Color32::from_rgb(52, 57, 63);
const TEXT: Color32 = Color32::from_rgb(236, 235, 230);
const MUTED: Color32 = Color32::from_rgb(162, 168, 176);
const AMBER: Color32 = Color32::from_rgb(255, 188, 119);
const BLUE: Color32 = Color32::from_rgb(150, 185, 237);
const GREEN: Color32 = Color32::from_rgb(142, 203, 174);
const DANGER: Color32 = Color32::from_rgb(255, 153, 145);

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Sequence,
    Groups,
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

#[derive(Clone)]
struct NodeDraft {
    source: Option<Frame>,
    frame: Frame,
    enabled: bool,
    kind: NodeKind,
    car: u16,
    target: Target,
}

#[derive(Clone)]
struct GroupDraft {
    source: Option<String>,
    name: String,
    cameras: Vec<String>,
    interval: Interval,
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
    tab: Tab,
    node: Option<NodeDraft>,
    group: Option<GroupDraft>,
    file: Option<FileDialog>,
    settings_edit: Option<Settings>,
    shortcut_capture: Option<bool>,
    shortcut_entry: Option<(bool, String)>,
    obs_test_id: u64,
    seek: Option<Frame>,
    notice: Option<String>,
    error: Option<String>,
    confirmation: Option<&'static str>,
    close_after: bool,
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
            tab: Tab::Sequence,
            node: None,
            group: None,
            file: None,
            settings_edit: None,
            shortcut_capture: None,
            shortcut_entry: None,
            obs_test_id: 0,
            seek: None,
            notice,
            error: None,
            confirmation: None,
            close_after: false,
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
        }
        if changed_source && self.status.demo && !self.dirty {
            self.open_demo();
        }
        if self.status.demo || self.dirty {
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
        self.tab = tab;
    }

    fn heading(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("SHOT PLANNER")
                    .strong()
                    .size(19.0)
                    .color(AMBER),
            );
            ui.separator();
            ui.label(RichText::new("iRacing replay editor").color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let settings = ui.add_enabled(
                    !self.status.running && self.status.recording.is_none(),
                    egui::Button::new("Settings"),
                );
                if settings.clicked() {
                    self.settings_edit = Some(self.settings.clone());
                }
                ui.menu_button("Project", |ui| {
                    if ui.button("New project").clicked() {
                        self.file_action_or_error("new");
                        ui.close();
                    }
                    if ui.button("Open project…").clicked() {
                        self.file_action_or_error("open");
                        ui.close();
                    }
                    if ui.button("Import legacy timeline…").clicked() {
                        self.file_action_or_error("import");
                        ui.close();
                    }
                    if ui.button("Save").clicked() {
                        self.save_current();
                        ui.close();
                    }
                    if ui.button("Save as…").clicked() {
                        self.open_file(FileTask::SaveAs);
                        ui.close();
                    }
                });
            });
        });
    }

    fn source_strip(&mut self, ui: &mut egui::Ui) {
        let snap = self.status.snapshot.clone();
        ui.horizontal_wrapped(|ui| {
            let (state, tint) = match &snap {
                Some(snap) if !snap.session.replay => ("Live session", DANGER),
                _ if self.status.demo => ("Demo replay", BLUE),
                Some(_) => ("iRacing connected", GREEN),
                None => ("Waiting for iRacing", AMBER),
            };
            ui.colored_label(tint, state);
            if let Some(snap) = &snap {
                ui.separator();
                ui.label(&snap.session.name);
                if let Some(id) = snap.session.id {
                    ui.label(
                        RichText::new(format!("#{id} · Session {}", snap.session_number + 1))
                            .color(MUTED),
                    );
                }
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
                if self.dirty {
                    self.error = Some("Save your project before switching replay sources".into());
                } else {
                    self.send(Intent::Connect {
                        demo: !self.status.demo,
                    });
                }
            }
        });
    }

    fn footer(&self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let (text, color) =
                if let Some(error) = self.error.as_ref().or(self.status.error.as_ref()) {
                    (error.as_str(), DANGER)
                } else if self.status.waiting {
                    ("Waiting for replay seek…", AMBER)
                } else if let Some(recording) = self.status.recording {
                    (recording, DANGER)
                } else if self.status.running {
                    ("Sequence running", GREEN)
                } else if self.dirty {
                    ("Unsaved project changes", AMBER)
                } else if let Some(notice) = &self.notice {
                    (notice.as_str(), MUTED)
                } else if !self.replay_ready() {
                    ("Open a saved replay in iRacing to enable transport", MUTED)
                } else {
                    ("Ready", MUTED)
                };
            ui.colored_label(color, text);
            if let Some((group, member)) = &self.status.rotation {
                ui.separator();
                ui.colored_label(AMBER, format!("{group} · Camera {}", member + 1));
            }
        });
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if self.settings_edit.is_some() || self.file.is_some() || self.confirmation.is_some() {
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::S)) {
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
        if close_requested && self.dirty && !self.close_after {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirmation = Some("close");
        }

        egui::TopBottomPanel::top("menu")
            .frame(panel_frame(PANEL, 14))
            .show(ctx, |ui| self.heading(ui));
        egui::TopBottomPanel::bottom("status")
            .frame(panel_frame(PANEL, 10))
            .show(ctx, |ui| self.footer(ui));
        egui::CentralPanel::default()
            .frame(panel_frame(BACKGROUND, 16))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("main scroll")
                    .show(ui, |ui| {
                        self.source_strip(ui);
                        ui.add_space(12.0);
                        self.transport_bar(ui);
                        ui.add_space(16.0);
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(self.tab == Tab::Sequence, "Sequence")
                                .clicked()
                            {
                                self.change_tab(Tab::Sequence);
                            }
                            if ui
                                .selectable_label(self.tab == Tab::Groups, "Camera groups")
                                .clicked()
                            {
                                self.change_tab(Tab::Groups);
                            }
                        });
                        ui.add_space(10.0);
                        match self.tab {
                            Tab::Sequence => self.sequence(ui),
                            Tab::Groups => self.groups(ui),
                        }
                    });
            });

        self.file_dialog(ctx);
        self.settings_dialog(ctx);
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
        .corner_radius(8)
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
    visual.widgets.hovered.weak_bg_fill = Color32::from_rgb(48, 52, 59);
    visual.selection.bg_fill = Color32::from_rgb(76, 57, 42);
    visual.selection.stroke = egui::Stroke::new(1.0, AMBER);
    ctx.set_visuals(visual);
    ctx.style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.spacing.interact_size.y = 30.0;
    });
}

fn primary(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).strong().color(BACKGROUND)).fill(AMBER)
}

fn time_code(frame: Frame) -> String {
    let fps = iracing_shot_planner::domain::REPLAY_FPS;
    let seconds = frame / fps;
    format!("{:02}:{:02}.{:02}", seconds / 60, seconds % 60, frame % fps)
}

fn driver_label(snap: &Snapshot, car: u16) -> String {
    snap.session
        .drivers
        .iter()
        .find(|d| d.raw_number == car)
        .map_or_else(
            || format!("Car {car}"),
            |d| format!("#{}  {}", d.number, d.name),
        )
}
