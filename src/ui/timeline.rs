use super::*;
use iracing_shot_planner::domain::{
    MAX_FIXED_CAMERA_INTERVAL, MAX_RANDOM_CAMERA_INTERVAL, MIN_CAMERA_INTERVAL,
};
use std::ops::Bound::{Excluded, Unbounded};

impl Planner {
    pub(super) fn transport_bar(&mut self, ui: &mut egui::Ui) {
        let snap = self.status.snapshot.clone();
        let frame = self.frame();
        let ready = self.replay_ready();
        card(PANEL, 12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(time_code(frame))
                        .monospace()
                        .size(26.0)
                        .strong(),
                );
                ui.label(
                    RichText::new(format!("Frame {frame}"))
                        .monospace()
                        .color(MUTED),
                );
                if let Some(snap) = &snap {
                    if let Some(driver) = snap
                        .session
                        .drivers
                        .iter()
                        .find(|driver| Some(driver.index) == snap.car)
                    {
                        ui.label(driver_label(snap, driver.raw_number));
                    }
                    if let Some(camera) = snap
                        .session
                        .cameras
                        .iter()
                        .find(|view| Some(view.number) == snap.camera)
                    {
                        ui.colored_label(AMBER, &camera.name);
                    }
                    if snap.speed.value != 0 {
                        ui.colored_label(
                            GREEN,
                            if snap.speed.slow {
                                format!("Slow {}", snap.speed.value)
                            } else {
                                format!("{}×", snap.speed.value)
                            },
                        );
                    }
                }
            });
            if self.settings.show_ruler {
                self.ruler(ui, snap.as_ref());
            }
            ui.add_enabled_ui(ready, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let playing = self.status.running
                        || snap.as_ref().is_some_and(|snap| snap.speed.value != 0);
                    if playing {
                        if ui.button("Pause").clicked() {
                            self.send(Intent::Stop);
                        }
                    } else if ui.add(primary("▶  Preview")).clicked() {
                        self.run_sequence(false);
                    }
                    if self.settings.show_capture {
                        if self.status.recording.is_some() {
                            if ui
                                .button(RichText::new("■  Stop recording").color(DANGER))
                                .clicked()
                            {
                                self.send(Intent::Stop);
                            }
                            if ui.button("Stop capture only").clicked() {
                                self.send(Intent::StopCapture);
                            }
                        } else if !playing
                            && ui.button(RichText::new("Run with recording").color(DANGER))
                                .on_hover_text("Execute the Start Recording and Stop Recording timeline events")
                                .clicked()
                        {
                            self.run_sequence(true);
                        }
                    }
                    ui.separator();
                    if ui.button("Start").on_hover_text("First frame").clicked() {
                        self.seek(0);
                    }
                    if ui.button("−1").on_hover_text("Previous frame").clicked() {
                        self.seek(frame.saturating_sub(1));
                    }
                    if ui.button("+1").on_hover_text("Next frame").clicked() {
                        self.seek(
                            frame
                                .saturating_add(1)
                                .min(snap.as_ref().map_or(MAX_FRAME, |snap| snap.end)),
                        );
                    }
                    ui.menu_button("Speed", |ui| {
                        for (name, value, slow) in [
                            ("Reverse 4×", -4, false),
                            ("Reverse", -1, false),
                            ("Reverse slow ½×", -2, true),
                            ("Normal", 1, false),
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
                    });
                    if self.settings.show_search {
                        ui.menu_button("Navigate", |ui| {
                            for (label, mode) in [
                                ("Previous lap", Search::PreviousLap),
                                ("Next lap", Search::NextLap),
                                ("Previous session", Search::PreviousSession),
                                ("Next session", Search::NextSession),
                            ] {
                                if ui.button(label).clicked() {
                                    self.transport(Command::Search(mode));
                                    ui.close();
                                }
                            }
                            if let Some(snap) = &snap {
                                if ui.button("Previous driver").clicked() {
                                    self.step_driver(snap, false);
                                    ui.close();
                                }
                                if ui.button("Next driver").clicked() {
                                    self.step_driver(snap, true);
                                    ui.close();
                                }
                                if let Some(camera_state) = snap.camera_state
                                    && ui
                                        .button(if camera_state & 8 == 0 {
                                            "Hide simulator UI"
                                        } else {
                                            "Show simulator UI"
                                        })
                                        .clicked()
                                {
                                    self.transport(Command::UiHidden(camera_state & 8 == 0));
                                    ui.close();
                                }
                            }
                        });
                    }
                    let mut input = self.seek.unwrap_or(frame);
                    if ui
                        .add(
                            egui::DragValue::new(&mut input)
                                .range(0..=MAX_FRAME)
                                .prefix("Frame "),
                        )
                        .changed()
                    {
                        self.seek = Some(input);
                    }
                    if ui.button("Go").clicked() {
                        self.seek(input);
                    }
                });
            });
        });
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
                car: drivers[index].raw_number,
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
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 58.0), egui::Sense::click());
        let painter = ui.painter_at(rect);
        let track = rect.shrink2(egui::vec2(4.0, 4.0));
        let span = track.width();
        let x = |frame: Frame| track.left() + span * (frame.min(end) as f32 / end as f32);
        painter.rect_filled(track, 6.0, BACKGROUND);
        let y = track.center().y + 6.0;
        painter.hline(track.x_range(), y, egui::Stroke::new(1.0, LINE));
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
                egui::FontId::monospace(10.0),
                MUTED,
            );
        }
        for (&frame, node) in &self.project.nodes {
            let color = if !node.enabled {
                MUTED
            } else if matches!(node.event, Event::Skip) {
                BLUE
            } else {
                AMBER
            };
            let px = x(frame);
            painter.circle_filled(egui::pos2(px, y - 6.0), 3.5, color);
        }
        if let Some(snap) = snap {
            let cursor = x(snap.frame);
            painter.line_segment(
                [
                    egui::pos2(cursor, track.top() + 3.0),
                    egui::pos2(cursor, y + 3.0),
                ],
                egui::Stroke::new(2.0, TEXT),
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
        ui.horizontal_wrapped(|ui| {
            ui.heading(&self.project.title);
            ui.colored_label(
                MUTED,
                format!(
                    "{} events{}",
                    self.project.nodes.len(),
                    if self.dirty { "  ·  Unsaved" } else { "" }
                ),
            );
        });
        ui.horizontal_wrapped(|ui| {
            let edit = !self.status.running;
            if ui.add_enabled(edit, primary("+  Camera cut")).clicked() {
                self.new_node(NodeKind::Cut);
            }
            ui.add_enabled_ui(edit, |ui| {
                ui.menu_button("+  Sequence action", |ui| {
                    for kind in [
                        NodeKind::Jump,
                        NodeKind::StartRecording,
                        NodeKind::StopRecording,
                    ] {
                        if ui.button(kind.label()).clicked() {
                            self.new_node(kind);
                            ui.close();
                        }
                    }
                });
            });
            ui.separator();
            let current = self
                .node
                .as_ref()
                .and_then(|node| node.source)
                .unwrap_or(self.frame());
            let prev = self
                .project
                .nodes
                .range(..current)
                .next_back()
                .map(|(&frame, _)| frame);
            let next = self
                .project
                .nodes
                .range((Excluded(current), Unbounded))
                .next()
                .map(|(&frame, _)| frame);
            for (label, frame) in [("Previous event", prev), ("Next event", next)] {
                if ui
                    .add_enabled(frame.is_some() && edit, egui::Button::new(label))
                    .clicked()
                    && let Some(frame) = frame
                {
                    self.select_node(frame);
                    if self.replay_ready() {
                        self.preview_node(frame);
                    }
                }
            }
            if ui
                .add_enabled(
                    edit && !self.project.nodes.is_empty(),
                    egui::Button::new("Clear events…"),
                )
                .clicked()
            {
                self.confirmation = Some("clear");
            }
        });
        ui.add_space(7.0);
        if ui.available_width() > 820.0 {
            let width = ui.available_width();
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(width - 335.0, 350.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| self.events(ui),
                );
                ui.allocate_ui_with_layout(
                    egui::vec2(325.0, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| self.node_inspector(ui),
                );
            });
        } else {
            self.events(ui);
            ui.add_space(8.0);
            self.node_inspector(ui);
        }
    }

    fn events(&mut self, ui: &mut egui::Ui) {
        card(PANEL, 10).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Timeline events").strong().size(15.0));
            if self.project.nodes.is_empty() {
                ui.colored_label(
                    MUTED,
                    "Add a camera cut or a sequence action at the playhead.",
                );
                return;
            }
            let rows: Vec<_> = self.project.nodes.keys().copied().collect();
            let selected = self.node.as_ref().and_then(|node| node.source);
            let mut click = None;
            egui::ScrollArea::vertical()
                .id_salt("events")
                .max_height(316.0)
                .show_rows(ui, 39.0, rows.len(), |ui, range| {
                    for index in range {
                        let frame = rows[index];
                        let node = &self.project.nodes[&frame];
                        let (kind, detail, tint) = match &node.event {
                            Event::Cut { car, target } => {
                                let car = self.status.snapshot.as_ref().map_or_else(
                                    || format!("Car {car}"),
                                    |snap| driver_label(snap, *car),
                                );
                                (
                                    if matches!(target, Target::Group(_)) {
                                        "Group"
                                    } else {
                                        "Cut"
                                    },
                                    format!("{} · {car}", target.label()),
                                    AMBER,
                                )
                            }
                            Event::Skip => (
                                "Jump",
                                self.project.skip_destination(frame).map_or_else(
                                    || "Needs a later enabled action".into(),
                                    |to| format!("To frame {to} · {}", time_code(to)),
                                ),
                                BLUE,
                            ),
                            Event::StartRecording => ("Record", "Start Recording".into(), DANGER),
                            Event::StopRecording => ("Record", "Stop Recording".into(), DANGER),
                        };
                        let selected = selected == Some(frame);
                        let active = self.status.active_node == Some(frame);
                        let response = row(
                            ui,
                            frame,
                            kind,
                            &detail,
                            if node.enabled { tint } else { MUTED },
                            selected,
                            active,
                        );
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
        });
    }

    fn new_node(&mut self, kind: NodeKind) {
        self.node = Some(NodeDraft {
            source: None,
            frame: self.frame(),
            kind,
            enabled: true,
            car: self.current_car().unwrap_or(0),
            target: Target::Camera(self.current_camera().unwrap_or_default()),
        });
    }

    fn select_node(&mut self, frame: Frame) {
        if let Some(node) = self.project.nodes.get(&frame) {
            let (car, target, kind) = match &node.event {
                Event::Cut { car, target } => (*car, target.clone(), NodeKind::Cut),
                Event::Skip => (0, Target::Camera(String::new()), NodeKind::Jump),
                Event::StartRecording => {
                    (0, Target::Camera(String::new()), NodeKind::StartRecording)
                }
                Event::StopRecording => (0, Target::Camera(String::new()), NodeKind::StopRecording),
            };
            self.node = Some(NodeDraft {
                source: Some(frame),
                frame,
                enabled: node.enabled,
                kind,
                car,
                target,
            });
        }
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

    fn node_inspector(&mut self, ui: &mut egui::Ui) {
        card(PANEL, 12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(mut draft) = self.node.take() else {
                ui.label(RichText::new("Event inspector").strong().size(15.0));
                ui.colored_label(
                    MUTED,
                    "Select a timeline event to edit its frame, car, or camera.",
                );
                return;
            };
            let mut keep = true;
            ui.label(RichText::new(draft.kind.label()).strong().size(15.0));
            ui.add_enabled_ui(!self.status.running, |ui| {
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
                ui.add_space(5.0);
                ui.horizontal_wrapped(|ui| {
                    let label = if draft.source.is_some() {
                        "Apply changes"
                    } else {
                        "Add event"
                    };
                    if ui.add(primary(label)).clicked() && self.save_node(&draft) {
                        draft.source = Some(draft.frame);
                    }
                    if let Some(frame) = draft.source {
                        if ui
                            .add_enabled(self.replay_ready(), egui::Button::new("Go to event"))
                            .clicked()
                        {
                            self.preview_node(frame);
                        }
                        if ui.button(RichText::new("Delete").color(DANGER)).clicked() {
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
        });
    }

    fn cut_picker(&self, ui: &mut egui::Ui, draft: &mut NodeDraft) {
        ui.label("Driver / car");
        if let Some(snap) = &self.status.snapshot {
            egui::ComboBox::from_id_salt("cut car")
                .width(ui.available_width().min(340.0))
                .selected_text(driver_label(snap, draft.car))
                .show_ui(ui, |ui| {
                    for driver in sorted_drivers(snap, &self.settings) {
                        ui.selectable_value(
                            &mut draft.car,
                            driver.raw_number,
                            format!("#{}  {}", driver.number, driver.name),
                        );
                    }
                });
        } else {
            ui.add(
                egui::DragValue::new(&mut draft.car)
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
                    ui.text_edit_singleline(name);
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

    fn save_node(&mut self, draft: &NodeDraft) -> bool {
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
        ui.horizontal_wrapped(|ui| {
            ui.heading("Camera groups");
            if ui
                .add_enabled(!self.status.running, primary("+  New group"))
                .clicked()
            {
                self.group = Some(GroupDraft {
                    source: None,
                    name: String::new(),
                    cameras: vec![self.current_camera().unwrap_or_default()],
                    interval: Interval::DEFAULT_FIXED,
                    order: CameraOrder::Sequential,
                });
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (name, group) in &self.project.groups {
                let selected =
                    self.group.as_ref().and_then(|draft| draft.source.as_ref()) == Some(name);
                if ui
                    .selectable_label(selected, format!("{name} · {}", group.cameras.len()))
                    .clicked()
                {
                    self.group = Some(GroupDraft {
                        source: Some(name.clone()),
                        name: name.clone(),
                        cameras: group.cameras.clone(),
                        interval: group.interval,
                        order: group.order,
                    });
                }
            }
        });
        if let Some(mut draft) = self.group.take() {
            let mut keep = true;
            card(PANEL, 14).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add_enabled_ui(!self.status.running, |ui| {
                    ui.label("Group name");
                    ui.text_edit_singleline(&mut draft.name);
                    ui.horizontal_wrapped(|ui| {
                        let random = matches!(draft.interval, Interval::Random { .. });
                        if ui.radio(!random, "Fixed interval").clicked() && random {
                            draft.interval = Interval::DEFAULT_FIXED;
                        }
                        if ui.radio(random, "Random interval").clicked() && !random {
                            draft.interval = Interval::DEFAULT_RANDOM;
                        }
                    });
                    ui.horizontal_wrapped(|ui| match &mut draft.interval {
                        Interval::Fixed { seconds } => {
                            ui.label("Wait");
                            ui.add(egui::DragValue::new(seconds)
                                .range(MIN_CAMERA_INTERVAL..=MAX_FIXED_CAMERA_INTERVAL).suffix(" s"));
                        }
                        Interval::Random { min_seconds, max_seconds } => {
                            ui.label("Minimum wait");
                            ui.add(egui::DragValue::new(min_seconds)
                                .range(MIN_CAMERA_INTERVAL..=MAX_RANDOM_CAMERA_INTERVAL).suffix(" s"));
                            ui.label("Maximum wait");
                            ui.add(egui::DragValue::new(max_seconds)
                                .range(MIN_CAMERA_INTERVAL..=MAX_RANDOM_CAMERA_INTERVAL).suffix(" s"));
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Camera order");
                        ui.radio_value(&mut draft.order, CameraOrder::Sequential, "Sequential");
                        ui.radio_value(&mut draft.order, CameraOrder::Random, "Random");
                    });
                    ui.colored_label(MUTED, "The group starts with the first camera. Random order avoids immediate repeats.");
                    let mut change = None;
                    let len = draft.cameras.len();
                    for (idx, camera) in draft.cameras.iter_mut().enumerate() {
                        ui.horizontal_wrapped(|ui| {
                            ui.monospace(format!("{:02}", idx + 1));
                            if let Some(snap) = &self.status.snapshot {
                                egui::ComboBox::from_id_salt(("group member", idx))
                                    .selected_text(if camera.is_empty() {
                                        "Choose camera"
                                    } else {
                                        camera.as_str()
                                    })
                                    .show_ui(ui, |ui| {
                                        for view in &snap.session.cameras {
                                            ui.selectable_value(
                                                camera,
                                                view.name.clone(),
                                                &view.name,
                                            );
                                        }
                                    });
                            } else {
                                ui.text_edit_singleline(camera);
                            }
                            for (label, other) in [
                                ("Up", idx.checked_sub(1)),
                                ("Down", (idx + 1 < len).then_some(idx + 1)),
                            ] {
                                if ui
                                    .add_enabled(other.is_some(), egui::Button::new(label))
                                    .clicked()
                                {
                                    change = Some((idx, other));
                                }
                            }
                            if ui.small_button("Remove").clicked() {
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
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("+  Camera").clicked() {
                            draft
                                .cameras
                                .push(self.current_camera().unwrap_or_default());
                        }
                        if ui.add(primary("Save group")).clicked() && self.save_group(&mut draft) {
                            self.notice = Some("Camera group saved".into());
                        }
                        if let Some(name) = &draft.source
                            && ui
                                .button(RichText::new("Delete group").color(DANGER))
                                .clicked()
                        {
                            if self.project.nodes.values().any(|node| {
                                matches!(&node.event, Event::Cut {
                                target: Target::Group(group), ..
                            } if group == name)
                            }) {
                                self.error = Some(
                                    "Change or delete cuts using this group before deleting it"
                                        .into(),
                                );
                            } else {
                                self.project.groups.remove(name);
                                self.mark_dirty();
                                keep = false;
                            }
                        }
                    });
                });
            });
            if keep {
                self.group = Some(draft);
            }
        } else {
            ui.colored_label(
                MUTED,
                "Create a group to rotate through cameras from a single cut.",
            );
        }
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

fn row(
    ui: &mut egui::Ui,
    frame: Frame,
    kind: &str,
    detail: &str,
    tint: Color32,
    selected: bool,
    active: bool,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 39.0), egui::Sense::click());
    let painter = ui.painter_at(rect);
    let bg = if selected {
        Color32::from_rgb(66, 49, 35)
    } else if response.hovered() {
        SURFACE
    } else {
        PANEL
    };
    painter.rect_filled(rect, 5.0, bg);
    if active || selected {
        painter.rect_filled(
            egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())),
            2.0,
            if active { GREEN } else { tint },
        );
    }
    let x = rect.left() + 11.0;
    let y = rect.center().y;
    painter.text(
        egui::pos2(x, y - 7.0),
        egui::Align2::LEFT_CENTER,
        time_code(frame),
        egui::FontId::monospace(13.0),
        TEXT,
    );
    painter.text(
        egui::pos2(x, y + 8.0),
        egui::Align2::LEFT_CENTER,
        frame,
        egui::FontId::monospace(10.0),
        MUTED,
    );
    painter.text(
        egui::pos2(x + 89.0, y),
        egui::Align2::LEFT_CENTER,
        kind,
        egui::FontId::proportional(13.0),
        tint,
    );
    painter.text(
        egui::pos2(x + 145.0, y),
        egui::Align2::LEFT_CENTER,
        detail,
        egui::FontId::proportional(14.0),
        TEXT,
    );
    let response = response.on_hover_text(detail);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            true,
            selected,
            format!("Frame {frame}, {kind}, {detail}"),
        )
    });
    response
}
