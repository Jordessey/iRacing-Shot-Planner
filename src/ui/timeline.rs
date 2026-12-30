use super::*;
use eframe::egui::Color32;
use iracing_shot_planner::domain::{
    MAX_FIXED_CAMERA_INTERVAL, MAX_RANDOM_CAMERA_INTERVAL, MIN_CAMERA_INTERVAL,
};
use std::ops::Bound::{Excluded, Unbounded};

impl Planner {
    pub(super) fn transport_bar(&mut self, ui: &mut egui::Ui) {
        let snap = self.status.snapshot.clone();
        let transport_enabled = self.replay_ready() && !self.status.waiting;
        let playing =
            self.status.running || snap.as_ref().is_some_and(|snap| snap.speed.value != 0);
        let capture_visible = self.settings.show_capture
            || snap
                .as_ref()
                .is_some_and(|snap| snap.camera_state.is_some());
        card(SURFACE).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = COMPACT_GAP;
            self.replay_readout(ui, snap.as_ref());
            if self.settings.show_ruler {
                self.ruler(ui, snap.as_ref());
            }
            ui.separator();

            let width = ui.available_width();
            let inline_navigation = width >= 900.0;
            let compact = !inline_navigation && ui.ctx().content_rect().height() < 550.0;
            let inline_capture = capture_visible && (width >= 1_440.0 || compact);
            ui.horizontal_wrapped(|ui| {
                ui.themed_section(transport_enabled, |ui| {
                    self.media_controls(ui, snap.as_ref(), playing)
                });
                if inline_navigation {
                    ui.separator();
                    ui.themed_section(transport_enabled, |ui| {
                        self.transport_fields(ui, snap.as_ref())
                    });
                }
                if inline_capture {
                    ui.separator();
                    self.capture_controls(ui, snap.as_ref(), playing, compact);
                }
            });
            if !inline_navigation {
                ui.themed_section(transport_enabled, |ui| {
                    self.transport_fields(ui, snap.as_ref())
                });
            }
            if capture_visible && !inline_capture {
                ui.horizontal_wrapped(|ui| {
                    self.capture_controls(ui, snap.as_ref(), playing, false)
                });
            }
        });
    }

    fn replay_readout(&self, ui: &mut egui::Ui, snap: Option<&Snapshot>) {
        let frame = self.frame();
        ui.horizontal_wrapped(|ui| {
            ui.monospace(format!("Frame {frame}"));
            ui.separator();
            ui.monospace(time_code(frame));
            if let Some(snap) = snap {
                ui.separator();
                ui.label(speed_label(snap.speed));
                if let Some(driver) = snap
                    .session
                    .drivers
                    .iter()
                    .find(|driver| Some(driver.index) == snap.car)
                {
                    ui.separator();
                    ui.label(driver_label(
                        Some(snap),
                        DriverFocus::Car(driver.raw_number),
                    ));
                }
                if let Some(camera) = snap
                    .session
                    .cameras
                    .iter()
                    .find(|view| Some(view.number) == snap.camera)
                {
                    ui.separator();
                    ui.colored_label(FOCUS, &camera.name);
                }
            }
        });
    }

    fn media_controls(&mut self, ui: &mut egui::Ui, snap: Option<&Snapshot>, playing: bool) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = COMPACT_GAP;
            let frame = self.frame();
            let end = snap.map_or(MAX_FRAME, |snap| snap.end);
            if media_button(ui, MediaIcon::Boundary(false), "First frame", false).clicked() {
                self.seek(0);
            }
            if media_button(ui, MediaIcon::Step(false), "Previous frame", false).clicked() {
                self.seek(frame.saturating_sub(1));
            }
            if media_button(ui, MediaIcon::Shuttle(false), "Reverse replay at 4×", false).clicked()
            {
                self.transport(Command::Speed(Speed {
                    value: -4,
                    slow: false,
                }));
            }
            let (icon, label) = if playing {
                (MediaIcon::Pause, "Pause playback")
            } else {
                (MediaIcon::Play, "Play sequence preview")
            };
            if media_button(ui, icon, label, true).clicked() {
                if playing {
                    self.send(Intent::Stop);
                } else {
                    self.run_sequence(false);
                }
            }
            if media_button(
                ui,
                MediaIcon::Shuttle(true),
                "Fast-forward replay at 4×",
                false,
            )
            .clicked()
            {
                self.transport(Command::Speed(Speed {
                    value: 4,
                    slow: false,
                }));
            }
            if media_button(ui, MediaIcon::Step(true), "Next frame", false).clicked() {
                self.seek(frame.saturating_add(1).min(end));
            }
            if media_button(ui, MediaIcon::Boundary(true), "Last frame", false).clicked() {
                self.seek(end);
            }
            ui.themed_section(snap.is_some_and(|snap| snap.native_available), |ui| {
                if media_button(
                    ui,
                    MediaIcon::Screenshot,
                    "Take screenshot in iRacing",
                    false,
                )
                .on_disabled_hover_text(
                    "Open a saved replay and enable video and screen capture in iRacing.",
                )
                .clicked()
                {
                    self.transport(Command::Screenshot);
                }
            });
        });
    }

    fn transport_fields(&mut self, ui: &mut egui::Ui, snap: Option<&Snapshot>) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = COMPACT_GAP;
            let mut input = self.seek.unwrap_or_else(|| self.frame());
            let entry = ui.add(
                egui::DragValue::new(&mut input)
                    .range(0..=MAX_FRAME)
                    .prefix("Frame "),
            );
            if entry.changed() {
                self.seek = Some(input);
            }
            if ui.button("Go").clicked()
                || entry.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))
            {
                self.seek(input);
            }
            ui.label("Speed");
            ui.menu_button(
                snap.map_or_else(|| "Paused".into(), |snap| speed_label(snap.speed)),
                |ui| {
                    for (name, value, slow) in [
                        ("Reverse 4×", -4, false),
                        ("Reverse", -1, false),
                        ("Reverse slow ½×", -2, true),
                        ("Normal 1×", 1, false),
                        ("Slow ½×", 2, true),
                        ("Slow ¼×", 4, true),
                        ("Fast 2×", 2, false),
                        ("Fast 4×", 4, false),
                        ("Fast 8×", 8, false),
                    ] {
                        if ui.button(name).clicked() {
                            self.transport(Command::Speed(Speed { value, slow }));
                            ui.close();
                        }
                    }
                },
            );
            if self.settings.show_search {
                ui.label("Navigate by");
                egui::ComboBox::from_id_salt("navigate by")
                    .width(78.0)
                    .selected_text(self.navigate.label())
                    .show_ui(ui, |ui| {
                        for target in [
                            Navigate::Lap,
                            Navigate::Incident,
                            Navigate::Session,
                            Navigate::Driver,
                            Navigate::Event,
                        ] {
                            ui.selectable_value(&mut self.navigate, target, target.label());
                        }
                    });
                if let Some(snapshot) = snap {
                    for (label, forward) in [("Previous", false), ("Next", true)] {
                        if ui.button(label).clicked() {
                            self.navigate_replay(snapshot, forward);
                        }
                    }
                }
            }
        });
    }

    fn capture_controls(
        &mut self,
        ui: &mut egui::Ui,
        snap: Option<&Snapshot>,
        playing: bool,
        in_menu: bool,
    ) {
        if let Some(state) = snap.and_then(|snap| snap.camera_state) {
            let mut visible = state & 8 == 0;
            if ui
                .themed_widget(
                    self.replay_ready(),
                    egui::Checkbox::new(&mut visible, "Sim UI visible"),
                )
                .changed()
            {
                self.transport(Command::UiHidden(!visible));
            }
        }
        if self.settings.show_capture {
            if in_menu {
                ui.menu_button("Recording", |ui| {
                    if self.recording_controls(ui, playing) {
                        ui.close();
                    }
                });
            } else {
                self.recording_controls(ui, playing);
            }
        }
    }

    fn recording_controls(&mut self, ui: &mut egui::Ui, playing: bool) -> bool {
        let recorder_configured =
            self.settings.recorder != iracing_shot_planner::domain::Recorder::None;
        let can_record = self.replay_ready()
            && !self.status.waiting
            && !playing
            && self.status.recording.is_none()
            && recorder_configured;
        if ui
            .themed_widget(
                can_record,
                accent_button("Run with Recording", RECORD, can_record && ui.is_enabled()),
            )
            .on_disabled_hover_text(
                "Open a saved replay, select a recorder, and pause before starting.",
            )
            .clicked()
        {
            self.run_sequence(true);
            return true;
        }
        ui.themed_section(self.status.recording.is_some(), |ui| {
            if ui.button("Stop Recording").clicked() {
                self.send(Intent::Stop);
                return true;
            }
            if ui.button("Stop Capture Only").clicked() {
                self.send(Intent::StopCapture);
                return true;
            }
            false
        })
        .inner
    }

    fn navigate_replay(&mut self, snap: &Snapshot, forward: bool) {
        match (self.navigate, forward) {
            (Navigate::Lap, true) => self.transport(Command::Search(Search::NextLap)),
            (Navigate::Lap, false) => self.transport(Command::Search(Search::PreviousLap)),
            (Navigate::Incident, true) => self.transport(Command::Search(Search::NextIncident)),
            (Navigate::Incident, false) => {
                self.transport(Command::Search(Search::PreviousIncident))
            }
            (Navigate::Session, true) => self.transport(Command::Search(Search::NextSession)),
            (Navigate::Session, false) => self.transport(Command::Search(Search::PreviousSession)),
            (Navigate::Driver, _) => self.step_driver(snap, forward),
            (Navigate::Event, _) => {
                let frame = self
                    .node
                    .as_ref()
                    .and_then(|node| node.source)
                    .unwrap_or(snap.frame);
                let next = if forward {
                    self.project
                        .nodes
                        .range((Excluded(frame), Unbounded))
                        .next()
                } else {
                    self.project.nodes.range(..frame).next_back()
                };
                if let Some((&frame, _)) = next {
                    self.select_node(frame);
                    self.preview_node(frame);
                }
            }
        }
    }

    fn step_driver(&mut self, snap: &Snapshot, forward: bool) {
        let drivers = sorted_drivers(snap, &self.settings);
        if drivers.is_empty() {
            return;
        }
        let current = drivers
            .iter()
            .position(|driver| Some(driver.index) == snap.car);
        let count = drivers.len();
        let index = if forward {
            current.map_or(0, |i| (i + 1) % count)
        } else {
            current.map_or(count - 1, |i| (i + count - 1) % count)
        };
        if let Some(camera) = self.current_camera() {
            self.transport(Command::Cut {
                car: DriverFocus::Car(drivers[index].raw_number),
                camera,
            });
        }
    }

    fn ruler(&mut self, ui: &mut egui::Ui, snap: Option<&Snapshot>) {
        let end = snap
            .map_or(0, |snap| snap.end)
            .max(self.project.nodes.last_key_value().map_or(0, |(&f, _)| f))
            .max(1);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 48.0), egui::Sense::click());
        let painter = ui.painter_at(rect);
        let track = rect.shrink2(egui::vec2(4.0, 4.0));
        let span = track.width();
        let x = |frame: Frame| track.left() + span * (frame.min(end) as f32 / end as f32);
        painter.rect_filled(track, RADIUS, BACKGROUND);
        let y = track.center().y + 2.0;
        painter.hline(track.x_range(), y, egui::Stroke::new(1.0, BORDER));
        let divisions = if span > 700.0 { 8 } else { 4 };
        for index in 0..=divisions {
            let frame = (u64::from(end) * index / divisions) as Frame;
            let px = x(frame);
            painter.line_segment(
                [egui::pos2(px, y), egui::pos2(px, y + 5.0)],
                egui::Stroke::new(1.0, MUTED),
            );
            let align = if index == 0 {
                egui::Align2::LEFT_TOP
            } else if index == divisions {
                egui::Align2::RIGHT_TOP
            } else {
                egui::Align2::CENTER_TOP
            };
            painter.text(
                egui::pos2(px, y + 6.0),
                align,
                time_code(frame),
                egui::FontId::monospace(SMALL),
                MUTED,
            );
        }
        for (&frame, node) in &self.project.nodes {
            let px = x(frame);
            let center = egui::pos2(px, y - 7.0);
            let tint = if node.enabled {
                match node.event {
                    Event::Cut { .. } => FOCUS,
                    Event::Skip => WARN,
                    Event::StartRecording | Event::StopRecording => ERROR,
                }
            } else {
                MUTED
            };
            match node.event {
                Event::Cut { .. } => {
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            center + egui::vec2(0.0, -5.0),
                            center + egui::vec2(-5.0, 4.0),
                            center + egui::vec2(5.0, 4.0),
                        ],
                        tint,
                        egui::Stroke::NONE,
                    ));
                }
                Event::Skip => {
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            center + egui::vec2(-5.0, -4.0),
                            center + egui::vec2(5.0, 0.0),
                            center + egui::vec2(-5.0, 4.0),
                        ],
                        tint,
                        egui::Stroke::NONE,
                    ));
                }
                Event::StartRecording => {
                    painter.circle_filled(center, 4.0, tint);
                }
                Event::StopRecording => {
                    painter.rect_filled(
                        egui::Rect::from_center_size(center, egui::vec2(8.0, 8.0)),
                        1.0,
                        tint,
                    );
                }
            }
        }
        if let Some(point) = response.hover_pos() {
            let hovered = self
                .project
                .nodes
                .iter()
                .filter(|&(&frame, _)| (x(frame) - point.x).abs() <= 6.0);
            let mut entries = hovered.peekable();
            if let Some((&frame, node)) = entries.next() {
                let label = format!("{} · Frame {frame}", node_kind(&node.event).label());
                let more = entries.count();
                response.clone().on_hover_text(if more > 0 {
                    format!(
                        "{label}
{more} more nearby"
                    )
                } else {
                    label
                });
            }
        }
        if let Some(snap) = snap {
            let cursor = x(snap.frame);
            painter.line_segment(
                [
                    egui::pos2(cursor, track.top() + 3.0),
                    egui::pos2(cursor, y + 3.0),
                ],
                FOCUS_OUTLINE,
            );
            if snap.session.replay
                && response.clicked()
                && let Some(point) = response.interact_pointer_pos()
            {
                self.seek(
                    (((point.x - track.left()) / span).clamp(0.0, 1.0) * end as f32).round()
                        as Frame,
                );
            }
        }
    }

    pub(super) fn sequence(&mut self, ui: &mut egui::Ui) {
        const INSPECTOR_WIDTH: f32 = 320.0;
        let mut reveal_inspector = self.sequence_actions(ui);
        ui.add_space(COMPACT_GAP);
        let size = ui.available_size();
        let column_layout = egui::Layout::top_down(egui::Align::Min);
        if size.x >= 976.0 && size.y >= 100.0 {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(size.x - INSPECTOR_WIDTH - GAP, size.y),
                    column_layout,
                    |ui| self.events(ui),
                );
                ui.allocate_ui_with_layout(
                    egui::vec2(INSPECTOR_WIDTH, size.y),
                    column_layout,
                    |ui| self.inspector_panel(ui, true),
                );
            });
        } else {
            egui::ScrollArea::vertical()
                .id_salt("stacked sequence")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let min_list_height = if self.project.nodes.is_empty() {
                        90.0
                    } else {
                        224.0
                    };
                    let list_height = (size.y * 0.62).max(min_list_height);
                    reveal_inspector |= ui
                        .allocate_ui_with_layout(
                            egui::vec2(ui.available_width(), list_height),
                            column_layout,
                            |ui| self.events(ui),
                        )
                        .inner;
                    let inspector = self.inspector_panel(ui, false);
                    if reveal_inspector {
                        inspector.scroll_to_me(Some(egui::Align::Min));
                    }
                });
        }
    }

    fn sequence_actions(&mut self, ui: &mut egui::Ui) -> bool {
        let mut added = false;
        ui.horizontal_wrapped(|ui| {
            let edit = !self.status.running;
            ui.themed_section(edit, |ui| {
                let button = accent_button("+ Add action", ACCENT, ui.is_enabled());
                egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
                    for kind in [
                        NodeKind::Cut,
                        NodeKind::Jump,
                        NodeKind::StartRecording,
                        NodeKind::StopRecording,
                    ] {
                        if ui.button(kind.label()).clicked() {
                            self.new_node(kind);
                            added = true;
                            ui.close();
                        }
                    }
                });
            });
            let count = self.project.nodes.len();
            let events = if count == 1 { "event" } else { "events" };
            ui.label(
                RichText::new(format!("{count} {events}"))
                    .small()
                    .color(MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .themed_widget(edit && count != 0, egui::Button::new("Clear timeline…"))
                    .clicked()
                {
                    self.confirmation = Some("clear");
                }
            });
        });
        added
    }

    fn events(&mut self, ui: &mut egui::Ui) -> bool {
        card(SURFACE)
            .show(ui, |ui| {
                let size = ui.available_size();
                ui.set_min_size(size);
                if self.project.nodes.is_empty() {
                    let content_height =
                        ui.text_style_height(&egui::TextStyle::Heading) + CONTROL_HEIGHT + GAP;
                    ui.add_space(((size.y - content_height) / 2.0).max(0.0));
                    return ui
                        .vertical_centered(|ui| {
                            ui.heading("No events yet");
                            if primary(ui, "Add camera cut", !self.status.running).clicked() {
                                self.new_node(NodeKind::Cut);
                                return true;
                            }
                            false
                        })
                        .inner;
                }
                let rows: Vec<_> = self.project.nodes.keys().copied().collect();
                let selected = self.node.as_ref().and_then(|node| node.source);
                let mut click = None;
                paint_row(
                    ui,
                    ["Frame", "Timecode", "Action", "Description"],
                    CONTROL,
                    TEXT,
                    &[],
                );
                let row_height = CONTROL_HEIGHT;
                let height = ui.available_height().max(row_height);
                egui::ScrollArea::vertical()
                    .id_salt("events")
                    .max_height(height)
                    .min_scrolled_height(height)
                    .auto_shrink([false, false])
                    .show_rows(ui, row_height, rows.len(), |ui, range| {
                        for index in range {
                            let frame = rows[index];
                            let node = &self.project.nodes[&frame];
                            let kind = node_kind(&node.event);
                            let detail = match &node.event {
                                Event::Cut { car, target } => {
                                    let car = driver_label(self.status.snapshot.as_ref(), *car);
                                    format!("{car} · {}", target.label())
                                }
                                Event::Skip => self.project.skip_destination(frame).map_or_else(
                                    || "No later enabled action".into(),
                                    |to| format!("To frame {to} · {}", time_code(to)),
                                ),
                                Event::StartRecording => "Begin capture".into(),
                                Event::StopRecording => "End capture".into(),
                            };
                            let selected = selected == Some(frame);
                            let active = self.status.active_node == Some(frame);
                            let invalid = match &node.event {
                                Event::Cut { car, target } => {
                                    self.cut_issue(*car, target).is_some()
                                }
                                Event::Skip => self.project.skip_destination(frame).is_none(),
                                _ => false,
                            };
                            let mut flags = Vec::with_capacity(3);
                            if active {
                                flags.push(("Active", OK));
                            }
                            if !node.enabled {
                                flags.push(("Disabled", MUTED));
                            }
                            if invalid {
                                flags.push(("Check", WARN));
                            }
                            let action = if kind == NodeKind::Jump {
                                "Jump"
                            } else {
                                kind.label()
                            };
                            let columns: [&str; 4] =
                                [&frame.to_string(), &time_code(frame), action, &detail];
                            let response = paint_row(
                                ui,
                                columns,
                                if selected { ACCENT } else { SURFACE },
                                if selected {
                                    ON_ACCENT
                                } else if node.enabled {
                                    TEXT
                                } else {
                                    MUTED
                                },
                                &flags,
                            );
                            let summary = format!(
                                "Frame {frame} · {} · {detail} {}",
                                kind.label(),
                                flags
                                    .iter()
                                    .map(|(label, _)| *label)
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            );
                            response.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::SelectableLabel,
                                    true,
                                    selected,
                                    &summary,
                                )
                            });
                            let response = response.on_hover_text(summary);
                            if response.clicked() {
                                click = Some((frame, response.double_clicked()));
                            }
                        }
                    });
                if let Some((frame, preview)) = click {
                    self.select_node(frame);
                    if preview && self.replay_ready() && !self.status.running {
                        self.preview_node(frame);
                    }
                }
                false
            })
            .inner
    }

    fn cut_issue(&self, car: DriverFocus, target: &Target) -> Option<&'static str> {
        let snap = self
            .status
            .snapshot
            .as_ref()
            .filter(|snap| snap.session.replay)?;
        if let DriverFocus::Car(number) = car
            && !snap
                .session
                .drivers
                .iter()
                .any(|driver| driver.raw_number == number)
        {
            return Some("Driver unavailable in this replay");
        }
        let missing = |name: &str| {
            !snap
                .session
                .cameras
                .iter()
                .any(|camera| camera.name == name)
        };
        match target {
            Target::Camera(name) if missing(name) => Some("Camera unavailable in this replay"),
            Target::Group(name)
                if self
                    .project
                    .groups
                    .get(name)
                    .is_none_or(|group| group.cameras.iter().any(|name| missing(name))) =>
            {
                Some("Camera group contains an unavailable camera")
            }
            _ => None,
        }
    }

    fn new_node(&mut self, kind: NodeKind) {
        self.node = Some(NodeDraft {
            source: None,
            frame: self.frame(),
            kind,
            enabled: true,
            car: DriverFocus::Car(self.current_car().unwrap_or(0)),
            target: Target::Camera(self.current_camera().unwrap_or_default()),
        });
    }

    fn select_node(&mut self, frame: Frame) {
        self.node = self
            .project
            .nodes
            .get(&frame)
            .map(|node| saved_draft(frame, node));
    }

    pub(super) fn node_has_changes(&self) -> bool {
        self.node.as_ref().is_some_and(|draft| {
            draft
                .source
                .and_then(|frame| {
                    self.project
                        .nodes
                        .get(&frame)
                        .map(|node| saved_draft(frame, node))
                })
                .as_ref()
                != Some(draft)
        })
    }

    fn preview_node(&mut self, frame: Frame) {
        let cut = self
            .project
            .nodes
            .get(&frame)
            .and_then(|node| match &node.event {
                Event::Skip | Event::StartRecording | Event::StopRecording => None,
                Event::Cut { car, target } => Some((
                    *car,
                    match target {
                        Target::Camera(camera) => camera.clone(),
                        Target::Group(group) => self.project.groups[group].cameras[0].clone(),
                    },
                )),
            });
        self.send(Intent::PreviewNode { frame, cut });
    }

    fn inspector_panel(&mut self, ui: &mut egui::Ui, fill: bool) -> egui::Response {
        card(SURFACE)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if fill {
                    ui.set_min_height(ui.available_height());
                    egui::ScrollArea::vertical()
                        .id_salt("event inspector")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.node_inspector(ui));
                } else {
                    self.node_inspector(ui);
                }
            })
            .response
    }

    fn node_inspector(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.node.take() else {
            ui.heading("Event inspector");
            ui.colored_label(
                MUTED,
                "Select a timeline event to edit its frame, car, or camera.",
            );
            return;
        };
        let mut keep = true;
        ui.heading(draft.kind.label());
        ui.themed_section(!self.status.running, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::DragValue::new(&mut draft.frame)
                        .range(0..=MAX_FRAME)
                        .prefix("Frame "),
                );
                if ui.button("Use playhead").clicked() {
                    draft.frame = self.frame();
                }
            });
            ui.checkbox(&mut draft.enabled, "Enabled");
            if draft.kind == NodeKind::Jump {
                let label = self.project.skip_destination(draft.frame).map_or_else(
                    || {
                        "Add a later enabled camera or recording action to activate this jump."
                            .into()
                    },
                    |end| format!("Destination: frame {end}"),
                );
                ui.colored_label(MUTED, label);
            } else if draft.kind == NodeKind::Cut {
                self.cut_picker(ui, &mut draft);
            } else {
                ui.colored_label(MUTED, "This action runs in Run with recording mode.");
            }
            if draft.kind == NodeKind::Cut
                && let Some(issue) = self.cut_issue(draft.car, &draft.target)
            {
                ui.colored_label(WARN, issue);
            }
            let duplicate =
                draft.source != Some(draft.frame) && self.project.nodes.contains_key(&draft.frame);
            if duplicate {
                ui.colored_label(ERROR, "Frame already used. Choose another frame.");
            }
            let changed = draft
                .source
                .and_then(|frame| {
                    self.project
                        .nodes
                        .get(&frame)
                        .map(|node| saved_draft(frame, node))
                })
                .as_ref()
                != Some(&draft);
            if changed && draft.source.is_some() {
                ui.colored_label(WARN, "Unapplied event changes");
            }
            ui.horizontal_wrapped(|ui| {
                let label = if draft.source.is_some() {
                    "Apply changes"
                } else {
                    "Add event"
                };
                if primary(ui, label, !duplicate && changed).clicked() && self.save_node(&draft) {
                    draft.source = Some(draft.frame);
                }
                if let Some(frame) = draft.source {
                    if changed
                        && ui.button("Revert").clicked()
                        && let Some(node) = self.project.nodes.get(&frame)
                    {
                        draft = saved_draft(frame, node);
                    }
                    if ui
                        .themed_widget(self.replay_ready(), egui::Button::new("Go to event"))
                        .clicked()
                    {
                        self.preview_node(frame);
                    }
                    if ui.button(RichText::new("Delete").color(ERROR)).clicked() {
                        self.project.nodes.remove(&frame);
                        self.mark_dirty();
                        keep = false;
                    }
                }
            });
        });
        if keep {
            self.node = Some(draft);
        }
    }

    fn cut_picker(&self, ui: &mut egui::Ui, draft: &mut NodeDraft) {
        ui.label("Driver / focus");
        let snap = self.status.snapshot.as_ref();
        let fixed_number = match draft.car {
            DriverFocus::Car(number) => number,
            _ => self.current_car().unwrap_or(0),
        };
        egui::ComboBox::from_id_salt("cut car")
            .width(ui.available_width().min(340.0))
            .selected_text(driver_label(snap, draft.car))
            .show_ui(ui, |ui| {
                for focus in DriverFocus::DYNAMIC {
                    ui.selectable_value(&mut draft.car, focus, focus.label());
                }
                ui.separator();
                if let Some(snap) = snap {
                    for driver in sorted_drivers(snap, &self.settings) {
                        ui.selectable_value(
                            &mut draft.car,
                            DriverFocus::Car(driver.raw_number),
                            format!("#{}  {}", driver.number, driver.name),
                        );
                    }
                } else {
                    ui.selectable_value(
                        &mut draft.car,
                        DriverFocus::Car(fixed_number),
                        "Car number",
                    );
                }
            });
        if snap.is_none()
            && let DriverFocus::Car(number) = &mut draft.car
        {
            ui.add(
                egui::DragValue::new(number)
                    .range(0..=i16::MAX as u16)
                    .prefix("Car "),
            );
        }
        ui.label("Camera or group");
        if let Some(snap) = &self.status.snapshot {
            egui::ComboBox::from_id_salt("cut camera")
                .width(ui.available_width().min(340.0))
                .selected_text(if draft.target.label().is_empty() {
                    "Choose camera"
                } else {
                    draft.target.label()
                })
                .show_ui(ui, |ui| {
                    for camera in &snap.session.cameras {
                        ui.selectable_value(
                            &mut draft.target,
                            Target::Camera(camera.name.clone()),
                            &camera.name,
                        );
                    }
                    if !self.project.groups.is_empty() {
                        ui.separator();
                    }
                    for group in self.project.groups.keys() {
                        ui.selectable_value(
                            &mut draft.target,
                            Target::Group(group.clone()),
                            format!("Group · {group}"),
                        );
                    }
                });
        } else {
            let mut selected = matches!(&draft.target, Target::Group(_));
            if ui.checkbox(&mut selected, "Use group").changed() {
                draft.target = if selected {
                    Target::Group(
                        self.project
                            .groups
                            .keys()
                            .next()
                            .cloned()
                            .unwrap_or_default(),
                    )
                } else {
                    Target::Camera(String::new())
                };
            }
            match &mut draft.target {
                Target::Camera(name) => {
                    ui.add(text_field(name));
                }
                Target::Group(name) => {
                    egui::ComboBox::from_id_salt("offline group")
                        .selected_text(name.as_str())
                        .show_ui(ui, |ui| {
                            for group in self.project.groups.keys() {
                                ui.selectable_value(name, group.clone(), group);
                            }
                        });
                }
            }
        }
    }

    pub(super) fn save_node(&mut self, draft: &NodeDraft) -> bool {
        if draft.source != Some(draft.frame) && self.project.nodes.contains_key(&draft.frame) {
            self.error = Some(format!("Frame {} already has an event", draft.frame));
            return false;
        }
        let event = match draft.kind {
            NodeKind::Jump => Event::Skip,
            NodeKind::StartRecording => Event::StartRecording,
            NodeKind::StopRecording => Event::StopRecording,
            NodeKind::Cut => {
                if draft.target.label().trim().is_empty()
                    || matches!(&draft.target, Target::Group(group) if !self.project.groups.contains_key(group))
                {
                    self.error = Some("Choose a camera or an existing group".into());
                    return false;
                }
                Event::Cut {
                    car: draft.car,
                    target: draft.target.clone(),
                }
            }
        };
        if let Some(old) = draft.source {
            self.project.nodes.remove(&old);
        }
        self.project.nodes.insert(
            draft.frame,
            Node {
                enabled: draft.enabled,
                event,
            },
        );
        self.error = None;
        self.mark_dirty();
        true
    }

    pub(super) fn groups(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        if width >= 780.0 {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(190.0, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| self.group_list(ui),
                );
                ui.allocate_ui_with_layout(
                    egui::vec2(width - 198.0, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| self.group_editor(ui),
                );
            });
        } else {
            self.group_list(ui);
            ui.add_space(COMPACT_GAP);
            self.group_editor(ui);
        }
        if let Some((group, member)) = &self.status.rotation {
            ui.add_space(COMPACT_GAP);
            badge(ui, &self.rotation_label(group, *member), FOCUS);
        }
    }

    fn group_list(&mut self, ui: &mut egui::Ui) {
        card(SURFACE).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Camera Groups");
            ui.separator();
            for (name, group) in &self.project.groups {
                let selected =
                    self.group.as_ref().and_then(|draft| draft.source.as_ref()) == Some(name);
                let label = format!("{name} ({})", group.cameras.len());
                if ui
                    .add_sized(
                        [ui.available_width(), CONTROL_HEIGHT],
                        egui::Button::selectable(selected, label),
                    )
                    .clicked()
                {
                    self.group = Some(GroupDraft {
                        source: Some(name.clone()),
                        name: name.clone(),
                        cameras: group.cameras.clone(),
                        interval: group.interval,
                        other_interval: match group.interval {
                            Interval::Fixed { .. } => Interval::DEFAULT_RANDOM,
                            Interval::Random { .. } => Interval::DEFAULT_FIXED,
                        },
                        order: group.order,
                    });
                }
            }
            if ui
                .themed_widget(!self.status.running, egui::Button::new("+ New Group"))
                .clicked()
            {
                self.group = Some(GroupDraft {
                    source: None,
                    name: String::new(),
                    cameras: vec![self.current_camera().unwrap_or_default()],
                    interval: Interval::DEFAULT_FIXED,
                    other_interval: Interval::DEFAULT_RANDOM,
                    order: CameraOrder::Sequential,
                });
            }
        });
    }

    fn group_editor(&mut self, ui: &mut egui::Ui) {
        card(SURFACE).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(mut draft) = self.group.take() else {
                ui.heading("Group editor");
                ui.colored_label(MUTED, "Select a camera group or create one.");
                return;
            };
            let mut keep = true;
            ui.heading(draft.source.as_ref().map_or_else(|| "New camera group".to_owned(), |name| format!("Group · {name}")));
            ui.separator();
            ui.themed_section(!self.status.running, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Name");
                    ui.add(text_field(&mut draft.name));
                });
                let width = ui.available_width();
                if width >= 680.0 {
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui_with_layout(egui::vec2(width - 298.0, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| self.group_members(ui, &mut draft));
                        ui.allocate_ui_with_layout(egui::vec2(290.0, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| Self::rotation_settings(ui, &mut draft));
                    });
                } else {
                    self.group_members(ui, &mut draft);
                    Self::rotation_settings(ui, &mut draft);
                }
                let used: Vec<_> = draft.source.as_ref().into_iter().flat_map(|name| {
                    self.project.nodes.iter().filter_map(move |(&frame, node)| {
                        matches!(&node.event, Event::Cut { target: Target::Group(group), .. } if group == name).then_some(frame)
                    })
                }).collect();
                let valid = draft.interval.validate().is_ok() && !draft.name.trim().is_empty()
                    && !draft.cameras.is_empty() && draft.cameras.iter().all(|name| !name.trim().is_empty());
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if primary(ui, "Save Group", valid).clicked() && self.save_group(&mut draft) {
                        self.notice = Some("Camera group saved".into());
                    }
                    if let Some(name) = &draft.source
                        && ui.themed_widget(used.is_empty(), egui::Button::new(RichText::new("Delete Group").color(if used.is_empty() && ui.is_enabled() { ERROR } else { MUTED }))).clicked()
                    {
                        self.project.groups.remove(name);
                        self.mark_dirty();
                        keep = false;
                    }
                    if !used.is_empty() {
                        let frames = used.iter().take(5).map(|frame| frame.to_string()).collect::<Vec<_>>().join(", ");
                        let suffix = if used.len() > 5 { format!(" and {} more", used.len() - 5) } else { String::new() };
                        ui.colored_label(MUTED, format!("Used by cuts at frames {frames}{suffix}."));
                    }
                });
            });
            if keep { self.group = Some(draft); }
        });
    }

    fn group_members(&mut self, ui: &mut egui::Ui, draft: &mut GroupDraft) {
        card(BACKGROUND).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading(format!("Cameras ({})", draft.cameras.len()));
            let mut change = None;
            let len = draft.cameras.len();
            for (idx, camera) in draft.cameras.iter_mut().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{:02}", idx + 1));
                    if let Some(snap) = &self.status.snapshot {
                        egui::ComboBox::from_id_salt(("group member", idx))
                            .selected_text(if camera.is_empty() {
                                "Choose camera"
                            } else {
                                camera.as_str()
                            })
                            .show_ui(ui, |ui| {
                                for view in &snap.session.cameras {
                                    ui.selectable_value(camera, view.name.clone(), &view.name);
                                }
                            });
                    } else {
                        ui.add(text_field(camera));
                    }
                    for (label, other) in [
                        ("Up", idx.checked_sub(1)),
                        ("Down", (idx + 1 < len).then_some(idx + 1)),
                    ] {
                        if ui
                            .themed_widget(other.is_some(), egui::Button::new(label))
                            .clicked()
                        {
                            change = Some((idx, other));
                        }
                    }
                    if ui.button("Remove").clicked() {
                        change = Some((idx, None));
                    }
                });
            }
            match change {
                Some((idx, Some(other))) => draft.cameras.swap(idx, other),
                Some((idx, None)) => {
                    draft.cameras.remove(idx);
                }
                None => {}
            }

            if ui.button("+ Add Camera").clicked() {
                draft
                    .cameras
                    .push(self.current_camera().unwrap_or_default());
            }
        });
    }

    fn rotation_settings(ui: &mut egui::Ui, draft: &mut GroupDraft) {
        card(BACKGROUND).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading("Rotation Timing");
            ui.horizontal_wrapped(|ui| {
                let random = matches!(draft.interval, Interval::Random { .. });
                if ui.radio(!random, "Fixed interval").clicked() && random {
                    std::mem::swap(&mut draft.interval, &mut draft.other_interval);
                }
                if ui.radio(random, "Random interval").clicked() && !random {
                    std::mem::swap(&mut draft.interval, &mut draft.other_interval);
                }
            });
            ui.horizontal_wrapped(|ui| match &mut draft.interval {
                Interval::Fixed { seconds } => {
                    ui.label("Wait");
                    ui.add(
                        egui::DragValue::new(seconds)
                            .range(MIN_CAMERA_INTERVAL..=MAX_FIXED_CAMERA_INTERVAL)
                            .suffix(" s"),
                    );
                }
                Interval::Random {
                    min_seconds,
                    max_seconds,
                } => {
                    ui.label("Minimum wait");
                    ui.add(
                        egui::DragValue::new(min_seconds)
                            .range(MIN_CAMERA_INTERVAL..=MAX_RANDOM_CAMERA_INTERVAL)
                            .suffix(" s"),
                    );
                    ui.label("Maximum wait");
                    ui.add(
                        egui::DragValue::new(max_seconds)
                            .range(MIN_CAMERA_INTERVAL..=MAX_RANDOM_CAMERA_INTERVAL)
                            .suffix(" s"),
                    );
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Camera order");
                ui.radio_value(&mut draft.order, CameraOrder::Sequential, "Sequential");
                ui.radio_value(&mut draft.order, CameraOrder::Random, "Random");
            });
            ui.colored_label(
                MUTED,
                "The group starts with the first camera. Random order avoids immediate repeats.",
            );

            if let Err(error) = draft.interval.validate() {
                ui.colored_label(ERROR, error);
            }
        });
    }

    fn save_group(&mut self, draft: &mut GroupDraft) -> bool {
        let name = draft.name.trim();
        if name.is_empty()
            || draft.cameras.is_empty()
            || draft.cameras.iter().any(|camera| camera.trim().is_empty())
        {
            self.error = Some("Give the group a name and choose at least one camera".into());
            return false;
        }
        if let Err(error) = draft.interval.validate() {
            self.error = Some(error);
            return false;
        }
        if draft.source.as_deref() != Some(name) && self.project.groups.contains_key(name) {
            self.error = Some("That group name is already in use".into());
            return false;
        }
        if let Some(old) = &draft.source
            && old != name
        {
            self.project.groups.remove(old);
            for node in self.project.nodes.values_mut() {
                if let Event::Cut {
                    target: Target::Group(group),
                    ..
                } = &mut node.event
                    && group == old
                {
                    *group = name.to_owned();
                }
            }
            if let Some(node) = &mut self.node
                && node.target == Target::Group(old.clone())
            {
                node.target = Target::Group(name.to_owned());
            }
        }
        self.project.groups.insert(
            name.to_owned(),
            Group {
                cameras: draft.cameras.clone(),
                interval: draft.interval,
                order: draft.order,
            },
        );
        draft.source = Some(name.to_owned());
        self.error = None;
        self.mark_dirty();
        true
    }
}

fn sorted_drivers<'a>(
    snap: &'a Snapshot,
    settings: &Settings,
) -> Vec<&'a iracing_shot_planner::backend::Driver> {
    let mut drivers: Vec<_> = snap
        .session
        .drivers
        .iter()
        .filter(|driver| {
            settings.show_inactive
                || Some(driver.index) == snap.car
                || (driver.index < 64 && snap.active_drivers & (1 << driver.index) != 0)
        })
        .collect();
    drivers.sort_by_key(|driver| {
        let position = snap.positions.get(driver.index).copied().unwrap_or(0);
        (
            if settings.sort_by_position && position > 0 {
                position
            } else {
                i32::MAX
            },
            driver.raw_number,
        )
    });
    drivers
}

fn node_kind(event: &Event) -> NodeKind {
    match event {
        Event::Cut { .. } => NodeKind::Cut,
        Event::Skip => NodeKind::Jump,
        Event::StartRecording => NodeKind::StartRecording,
        Event::StopRecording => NodeKind::StopRecording,
    }
}

fn saved_draft(frame: Frame, node: &Node) -> NodeDraft {
    let (car, target) = match &node.event {
        Event::Cut { car, target } => (*car, target.clone()),
        _ => (DriverFocus::Car(0), Target::Camera(String::new())),
    };
    NodeDraft {
        source: Some(frame),
        frame,
        enabled: node.enabled,
        kind: node_kind(&node.event),
        car,
        target,
    }
}

#[derive(Clone, Copy)]
enum MediaIcon {
    Boundary(bool),
    Step(bool),
    Shuttle(bool),
    Play,
    Pause,
    Screenshot,
}

fn media_button(ui: &mut egui::Ui, icon: MediaIcon, label: &str, primary: bool) -> egui::Response {
    let mut button = egui::Button::new(())
        .min_size(egui::vec2(if primary { 48.0 } else { 34.0 }, 34.0))
        .corner_radius(RADIUS);
    if primary && ui.is_enabled() {
        button = button.fill(ACCENT);
    }
    let response = ui.add(button);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let painter = ui.painter_at(response.rect);
    let center = response.rect.center();
    let tint = ui.style().interact(&response).fg_stroke.color;
    let triangle = |dx: f32, half_width: f32, half_height: f32, forward: bool| {
        let direction = if forward { 1.0 } else { -1.0 };
        let position = center + egui::vec2(dx, 0.0);
        let base = -half_width * direction;
        painter.add(egui::Shape::convex_polygon(
            vec![
                position + egui::vec2(base, -half_height),
                position + egui::vec2(-base, 0.0),
                position + egui::vec2(base, half_height),
            ],
            tint,
            egui::Stroke::NONE,
        ));
    };
    let bar = |dx: f32, width: f32, height: f32| {
        painter.rect_filled(
            egui::Rect::from_center_size(center + egui::vec2(dx, 0.0), egui::vec2(width, height)),
            0.7,
            tint,
        );
    };
    match icon {
        MediaIcon::Boundary(forward) => {
            let direction = if forward { 1.0 } else { -1.0 };
            bar(8.0 * direction, 2.0, 12.0);
            triangle(-5.0 * direction, 3.75, 5.0, forward);
            triangle(2.0 * direction, 3.75, 5.0, forward);
        }
        MediaIcon::Step(forward) => {
            let direction = if forward { 1.0 } else { -1.0 };
            bar(6.0 * direction, 2.0, 12.0);
            triangle(-1.5 * direction, 4.5, 5.25, forward);
        }
        MediaIcon::Shuttle(forward) => {
            triangle(-4.5, 4.5, 6.0, forward);
            triangle(4.5, 4.5, 6.0, forward);
        }
        MediaIcon::Play => triangle(0.75, 7.5, 8.5, true),
        MediaIcon::Pause => {
            bar(-3.5, 4.0, 15.0);
            bar(3.5, 4.0, 15.0);
        }
        MediaIcon::Screenshot => {
            let body =
                egui::Rect::from_center_size(center + egui::vec2(0.0, 1.0), egui::vec2(16.0, 11.0));
            let stroke = egui::Stroke::new(1.5, tint);
            painter.rect_stroke(body, 2.0, stroke, egui::StrokeKind::Inside);
            painter.circle_stroke(center + egui::vec2(0.0, 1.0), 2.5, stroke);
            painter.rect_filled(
                egui::Rect::from_center_size(center - egui::vec2(0.0, 5.0), egui::vec2(6.0, 3.0)),
                1.0,
                tint,
            );
        }
    }
    response.on_hover_text(match icon {
        MediaIcon::Play => "Play sequence preview (Space). Recording actions are skipped.",
        MediaIcon::Pause => "Pause playback (Space)",
        _ => label,
    })
}

fn speed_label(speed: Speed) -> String {
    match (speed.value, speed.slow) {
        (0, _) => "Paused".into(),
        (value, true) => format!("Slow {value}"),
        (value, false) => format!("{value}×"),
    }
}

fn paint_row(
    ui: &mut egui::Ui,
    columns: [&str; 4],
    background: Color32,
    color: Color32,
    flags: &[(&str, Color32)],
) -> egui::Response {
    let header = background == CONTROL;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), CONTROL_HEIGHT),
        if header {
            egui::Sense::hover()
        } else {
            egui::Sense::click()
        },
    );
    let painter = ui.painter_at(rect);
    let fill = if !header && response.hovered() && background == SURFACE {
        CONTROL
    } else {
        background
    };
    painter.rect_filled(rect, RADIUS, fill);
    if response.has_focus() {
        painter.rect_stroke(
            rect.shrink(0.5),
            RADIUS,
            FOCUS_OUTLINE,
            egui::StrokeKind::Inside,
        );
    }
    let right = rect.right() - 5.0;
    let left = rect.left() + 6.0;
    let mut boundary = right;
    for &(flag, tint) in flags.iter().rev() {
        let galley = painter.layout_no_wrap(flag.into(), egui::FontId::proportional(SMALL), tint);
        let width = galley.size().x + GAP;
        boundary -= width;
        let chip = egui::Rect::from_min_size(
            egui::pos2(boundary, rect.center().y - GAP - 2.0),
            egui::vec2(width, (GAP + 2.0) * 2.0),
        );
        painter.rect_filled(chip, RADIUS, BACKGROUND);
        painter.galley(chip.center() - galley.size() / 2.0, galley, tint);
        boundary -= COMPACT_GAP;
    }
    let starts = [left, left + 88.0, left + 192.0, left + 308.0];
    for (index, text) in columns.into_iter().enumerate() {
        let font = if !header && index < 2 {
            egui::FontId::monospace(BODY)
        } else {
            egui::FontId::proportional(BODY)
        };
        let end = starts.get(index + 1).copied().unwrap_or(boundary);
        let width = end - starts[index] - 5.0;
        if width <= 6.0 {
            continue;
        }
        let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = painter.layout_job(job);
        painter.galley(
            egui::pos2(starts[index], rect.center().y - galley.size().y / 2.0),
            galley,
            color,
        );
    }
    response
}
