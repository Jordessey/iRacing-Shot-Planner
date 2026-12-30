use super::*;
use iracing_shot_planner::domain::{Recorder, Shortcut};

impl Planner {
    pub(super) fn save_current(&mut self) {
        if let Some(path) = self.project_path.clone() {
            self.save(path);
        } else {
            self.open_file(FileTask::SaveAs);
        }
    }

    pub(super) fn file_action_or_error(&mut self, action: &'static str) {
        if self.status.running || self.status.recording.is_some() {
            self.error = Some("Stop the sequence and recorder before switching projects".into());
        } else if self.dirty {
            self.confirmation = Some(action);
        } else {
            self.file_action(action);
        }
    }

    fn file_action(&mut self, action: &str) {
        match action {
            "new" => self.replace_project(
                Project {
                    session_id: self
                        .status
                        .snapshot
                        .as_ref()
                        .and_then(|snap| snap.session.id),
                    ..Project::default()
                },
                None,
                false,
            ),
            "open" => self.open_file(FileTask::Open),
            "import" => self.open_file(FileTask::Import),
            "clear" => {
                if !self.status.running {
                    self.project.nodes.clear();
                    self.node = None;
                    self.mark_dirty();
                }
            }
            _ => {}
        }
    }

    pub(super) fn open_file(&mut self, task: FileTask) {
        let path = match task {
            FileTask::SaveAs => self
                .project_path
                .clone()
                .unwrap_or_else(|| self.root.join("projects").join("replay.shotplan.json")),
            _ => self.root.join("projects"),
        };
        self.file = Some(FileDialog {
            task,
            path: path.display().to_string(),
            overwrite: false,
            title: self.project.title.clone(),
        });
    }

    pub(super) fn file_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.file.take() else {
            return;
        };
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("project file")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.0).clamp(320.0, 490.0));
            ui.heading(match dialog.task {
                FileTask::Open => "Open project",
                FileTask::Import => "Import legacy timeline",
                FileTask::SaveAs => "Save project as",
            });
            ui.label(if dialog.task == FileTask::Import {
                "Path to the original .timeline file"
            } else {
                "Project file path"
            });
            if ui
                .add(egui::TextEdit::singleline(&mut dialog.path).desired_width(f32::INFINITY))
                .changed()
            {
                dialog.overwrite = false;
                self.error = None;
            }
            if dialog.task == FileTask::SaveAs {
                ui.label("Project title");
                ui.text_edit_singleline(&mut dialog.title);
            }
            if dialog.overwrite {
                ui.colored_label(
                    AMBER,
                    "A file exists at this path. Choose Replace file to overwrite it.",
                );
            }
            if let Some(error) = &self.error {
                ui.colored_label(DANGER, error);
            }
            ui.horizontal(|ui| {
                let action = match dialog.task {
                    FileTask::Open => "Open",
                    FileTask::Import => "Import",
                    FileTask::SaveAs if dialog.overwrite => "Replace file",
                    FileTask::SaveAs => "Save",
                };
                if ui.add(primary(action)).clicked() {
                    close = self.apply_file_dialog(&mut dialog);
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if !close && !modal.should_close() {
            self.file = Some(dialog);
        }
    }

    fn apply_file_dialog(&mut self, dialog: &mut FileDialog) -> bool {
        let trimmed = dialog.path.trim().trim_matches('"');
        if trimmed.is_empty() {
            self.error = Some("Enter a file path".into());
            return false;
        }
        let path = PathBuf::from(trimmed);
        if dialog.task == FileTask::SaveAs {
            if !dialog.overwrite && path.exists() && self.project_path.as_ref() != Some(&path) {
                dialog.overwrite = true;
                return false;
            }
            if dialog.title.trim().is_empty() {
                self.error = Some("Enter a project title".into());
                return false;
            }
            let old_title =
                std::mem::replace(&mut self.project.title, dialog.title.trim().to_owned());
            if self.save(path) {
                self.autosave = false;
                return true;
            }
            self.project.title = old_title;
            return false;
        }
        let result = if dialog.task == FileTask::Open {
            storage::load_project(&path)
        } else {
            storage::import_legacy(&path)
        };
        match result {
            Ok(project) => {
                let imported = dialog.task == FileTask::Import;
                self.replace_project(project, (!imported).then_some(path), false);
                self.dirty = imported;
                self.error = None;
                self.notice = Some(
                    if imported {
                        "Legacy timeline imported"
                    } else {
                        "Project opened"
                    }
                    .into(),
                );
                true
            }
            Err(error) => {
                self.error = Some(format!("Opening {}: {error}", path.display()));
                false
            }
        }
    }

    pub(super) fn confirmation_dialog(&mut self, ctx: &egui::Context) {
        let Some(action) = self.confirmation else {
            return;
        };
        let mut close = false;
        let response = egui::Modal::new(egui::Id::new("confirm")).show(ctx, |ui| {
            ui.set_width(350.0);
            if action == "clear" {
                ui.heading("Clear timeline events?");
                ui.label("This removes every action in the current project.");
            } else {
                ui.heading("Discard unsaved changes?");
                ui.label("Save the current project before continuing to keep your edits.");
            }
            ui.horizontal(|ui| {
                let label = if action == "clear" {
                    "Clear timeline"
                } else {
                    "Discard changes"
                };
                if ui.button(RichText::new(label).color(DANGER)).clicked() {
                    close = true;
                    if action == "close" {
                        self.close_after = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    } else {
                        self.file_action(action);
                    }
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if close || response.should_close() {
            self.confirmation = None;
        }
    }

    pub(super) fn settings_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.settings_edit.take() else {
            return;
        };
        if let Some(start) = self.shortcut_capture {
            let pressed = ctx.input(|input| {
                input.events.iter().find_map(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } => Some((*key, *modifiers)),
                    _ => None,
                })
            });
            if let Some((key, modifiers)) = pressed {
                self.shortcut_capture = None;
                if key != Key::Escape {
                    match recorded_shortcut(key, modifiers) {
                        Ok(shortcut) => {
                            if let Some((on, off)) = draft.shortcut_bindings() {
                                *if start { on } else { off } = Some(shortcut);
                            }
                            self.error = None;
                            ctx.input_mut(|input| {
                                input.consume_key(modifiers, key);
                            });
                        }
                        Err(error) => self.error = Some(error),
                    }
                } else {
                    ctx.input_mut(|input| {
                        input.consume_key(modifiers, key);
                    });
                }
            }
        }
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("settings")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 50.0).clamp(320.0, 510.0));
            ui.heading("Settings");
            egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 155.0).max(230.0)).show(ui, |ui| {
                ui.label(RichText::new("Recording").strong());
                egui::ComboBox::from_id_salt("recorder").selected_text(draft.recorder.label()).show_ui(ui, |ui| {
                    for mode in Recorder::ALL {
                        if ui.selectable_value(&mut draft.recorder, mode, mode.label()).changed() {
                            self.shortcut_capture = None;
                            self.shortcut_entry = None;
                            self.obs_test_id = self.obs_test_id.wrapping_add(1);
                        }
                    }
                });
                match draft.recorder {
                    Recorder::Obs => ui.colored_label(MUTED, "Enable the WebSocket server in OBS under Tools → WebSocket Server Settings."),
                    Recorder::InSim => ui.colored_label(MUTED, "Enable video and screen capture in iRacing, then restart the simulator."),
                    Recorder::ShadowPlay => ui.colored_label(MUTED, "Assign the same shortcut as your NVIDIA recording toggle, or set separate bindings if your recorder supports them."),
                    Recorder::None => ui.colored_label(MUTED, "Choose a recording method to use Run with recording."),
                };
                if draft.recorder == Recorder::Obs {
                    let mut edited = false;
                    ui.horizontal_wrapped(|ui| {
                        ui.label("OBS WebSocket port");
                        edited |= ui.add(egui::DragValue::new(&mut draft.obs.port).range(1..=65535)).changed();
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("OBS password");
                        edited |= ui.add(egui::TextEdit::singleline(&mut draft.obs.password)
                            .password(true).hint_text("If required")).changed();
                    });
                    ui.colored_label(MUTED, "Connects to OBS on this computer. The password is kept until Shot Planner closes.");
                    if edited {
                        self.obs_test_id = self.obs_test_id.wrapping_add(1);
                    }
                    if ui.button("Test connection").clicked() {
                        self.obs_test_id = self.obs_test_id.wrapping_add(1);
                        self.send(Intent::TestObs { id: self.obs_test_id, settings: draft.obs.clone() });
                    }
                    if let Some((id, result)) = &self.status.obs_test
                        && *id == self.obs_test_id
                    {
                        match result {
                            Ok(()) => ui.colored_label(MUTED, "Connected to OBS WebSocket."),
                            Err(error) => ui.colored_label(DANGER, error),
                        };
                    }
                }
                if draft.recorder == Recorder::InSim
                    && ui.checkbox(&mut draft.native_hotkeys, "Use recording hotkeys instead of SDK commands").changed()
                {
                    self.shortcut_capture = None;
                    self.shortcut_entry = None;
                }
                let mut defaults = Settings { recorder: draft.recorder, native_hotkeys: draft.native_hotkeys, ..Settings::default() };
                if let Some(((on, off), (default_on, default_off))) =
                    draft.shortcut_bindings().zip(defaults.shortcut_bindings())
                {
                    for (start, binding, default) in [(true, &mut *on, default_on), (false, &mut *off, default_off)] {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(if start { "Start recording" } else { "Stop recording" });
                            ui.monospace(binding.as_ref().map_or_else(|| "Unassigned".into(), Shortcut::label));
                            let capture = if self.shortcut_capture == Some(start) { "Press shortcut (Esc cancels)" } else { "Record shortcut" };
                            if ui.button(capture).clicked() {
                                self.shortcut_entry = None;
                                self.shortcut_capture = Some(start);
                            }
                            if ui.button("Type shortcut").on_hover_text("Enter a key such as F21 without pressing it").clicked() {
                                self.shortcut_capture = None;
                                self.shortcut_entry = Some((start, binding.as_ref().map_or_else(String::new, Shortcut::label)));
                                self.error = None;
                            }
                            if ui.small_button("Clear").clicked() {
                                *binding = None;
                                self.shortcut_capture = None;
                                self.shortcut_entry = None;
                            }
                            if ui.small_button("Default").clicked() {
                                *binding = default.clone();
                                self.shortcut_capture = None;
                                self.shortcut_entry = None;
                            }
                        });
                        if self.shortcut_entry.as_ref().is_some_and(|(on, _)| *on == start)
                            && let Some((_, mut text)) = self.shortcut_entry.take()
                        {
                            let mut keep = true;
                            ui.horizontal_wrapped(|ui| {
                                let input = ui.add(egui::TextEdit::singleline(&mut text)
                                    .hint_text("F21 or Ctrl+Shift+R").desired_width(180.0));
                                let enter = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                                if ui.button("Apply shortcut").clicked() || enter {
                                    match typed_shortcut(&text) {
                                        Ok(shortcut) => {
                                            *binding = Some(shortcut);
                                            self.error = None;
                                            keep = false;
                                        }
                                        Err(error) => self.error = Some(error),
                                    }
                                }
                                if ui.button("Cancel entry").clicked() {
                                    self.error = None;
                                    keep = false;
                                }
                            });
                            if keep { self.shortcut_entry = Some((start, text)); }
                        }
                    }
                    if on.is_some() && on == off {
                        ui.colored_label(AMBER, "Start and stop share a shortcut. Use this with a recorder toggle binding.");
                    }
                }
                ui.checkbox(&mut draft.hide_ui_recording, "Hide simulator UI during recording");
                ui.checkbox(&mut draft.hide_ui_playback, "Hide simulator UI during preview");
                ui.separator();
                ui.label(RichText::new("Workspace").strong());
                ui.checkbox(&mut draft.show_inactive, "Show inactive drivers");
                ui.checkbox(&mut draft.sort_by_position, "Sort drivers by race position");
                ui.checkbox(&mut draft.always_on_top, "Keep window on top");
                ui.checkbox(&mut draft.show_ruler, "Show visual timeline");
                ui.checkbox(&mut draft.show_capture, "Show recording controls");
                ui.checkbox(&mut draft.show_search, "Show lap and session navigation");
            });
            if let Some(error) = &self.error { ui.colored_label(DANGER, error); }
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(self.shortcut_entry.is_none(), primary("Save settings")).clicked() {
                    if let Err(error) = storage::save_settings(&self.root.join("settings.json"), &draft) {
                        self.error = Some(format!("Saving settings: {error}"));
                    } else {
                        self.settings = draft.clone();
                        self.sync_preview();
                        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if draft.always_on_top {
                            egui::WindowLevel::AlwaysOnTop
                        } else { egui::WindowLevel::Normal }));
                        self.notice = Some("Settings saved".into());
                        self.error = None;
                        close = true;
                    }
                }
                if ui.button("Restore defaults").clicked() {
                    let size = draft.window_size;
                    draft = Settings { window_size: size, ..Settings::default() };
                    self.obs_test_id = self.obs_test_id.wrapping_add(1);
                    self.shortcut_capture = None;
                    self.shortcut_entry = None;
                }
                if ui.button("Cancel").clicked() { close = true; }
            });
        });
        if close || modal.should_close() {
            self.obs_test_id = self.obs_test_id.wrapping_add(1);
            self.shortcut_capture = None;
            self.shortcut_entry = None;
        } else {
            self.settings_edit = Some(draft);
        }
    }
}

fn recorded_shortcut(key: Key, modifiers: egui::Modifiers) -> Result<Shortcut, String> {
    shortcut_from_key(key, modifiers, false)
}

fn typed_shortcut(text: &str) -> Result<Shortcut, String> {
    let mut parts = text.split('+').map(str::trim);
    let key_name = parts.next_back().unwrap_or_default();
    let key = Key::ALL
        .iter()
        .copied()
        .find(|key| key.name().eq_ignore_ascii_case(key_name))
        .ok_or_else(|| "Enter a supported key such as F21 or Ctrl+Shift+R".to_owned())?;
    let mut modifiers = egui::Modifiers::NONE;
    let mut win = false;
    for part in parts {
        let modifier = match part.to_ascii_lowercase().as_str() {
            "ctrl" => &mut modifiers.ctrl,
            "shift" => &mut modifiers.shift,
            "alt" => &mut modifiers.alt,
            "win" => &mut win,
            _ => return Err(format!("Unknown shortcut modifier ‘{part}’")),
        };
        if *modifier {
            return Err(format!("Shortcut modifier ‘{part}’ is repeated"));
        }
        *modifier = true;
    }
    shortcut_from_key(key, modifiers, win)
}

fn shortcut_from_key(key: Key, modifiers: egui::Modifiers, win: bool) -> Result<Shortcut, String> {
    let shortcut = Shortcut {
        ctrl: modifiers.ctrl,
        shift: modifiers.shift,
        alt: modifiers.alt,
        win,
        key: key.name().to_owned(),
    };
    shortcut.validate_assignment()?;
    Ok(shortcut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_shortcut_supports_intercepted_f21_and_validates_input() {
        let shortcut = typed_shortcut(" f21 ").unwrap();
        assert_eq!(shortcut.label(), "F21");
        assert_eq!(shortcut.virtual_key().unwrap(), 0x84);
        assert_eq!(
            typed_shortcut(" ctrl + Shift + r ").unwrap().label(),
            "Ctrl+Shift+R"
        );
        for invalid in ["", "F25", "F21+F22", "Ctrl+Ctrl+F21", "Alt+F4", "Ctrl+S"] {
            assert!(typed_shortcut(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn shortcut_capture_maps_digits_and_navigation_keys() {
        let digit = recorded_shortcut(Key::Num1, egui::Modifiers::CTRL).unwrap();
        assert_eq!(digit.label(), "Ctrl+1");
        assert_eq!(digit.virtual_key().unwrap(), 0x31);
        let arrow = recorded_shortcut(Key::ArrowRight, egui::Modifiers::ALT).unwrap();
        assert_eq!(arrow.label(), "Alt+Right");
        assert_eq!(arrow.virtual_key().unwrap(), 0x27);
        let f22 = recorded_shortcut(Key::F22, egui::Modifiers::NONE).unwrap();
        assert_eq!(
            (f22.label().as_str(), f22.virtual_key().unwrap()),
            ("F22", 0x85)
        );
        assert!(recorded_shortcut(Key::ArrowRight, egui::Modifiers::NONE).is_err());
    }
}
