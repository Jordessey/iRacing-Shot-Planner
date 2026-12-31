use super::*;

impl Planner {
    pub(super) fn quick_switch_panels(&mut self, ui: &mut egui::Ui, stacked: bool) {
        let available = ui.available_size();
        let (layout, size) = if stacked {
            (
                egui::Layout::top_down(egui::Align::Min),
                egui::vec2(available.x, (available.y - GAP) * 0.5),
            )
        } else {
            (
                egui::Layout::left_to_right(egui::Align::Min),
                egui::vec2((available.x - GAP) * 0.5, available.y),
            )
        };
        let snapshot = self.status.snapshot.clone();
        let snap = snapshot.as_ref();
        let can_switch = self.replay_ready() && !self.status.waiting;
        let column = egui::Layout::top_down(egui::Align::Min);
        ui.with_layout(layout, |ui| {
            ui.allocate_ui_with_layout(size, column, |ui| {
                quick_switch_card(ui, "Drivers", |ui| {
                    let Some(snap) = snap.filter(|snap| !snap.session.drivers.is_empty()) else {
                        ui.colored_label(MUTED, "No drivers available");
                        return;
                    };
                    for driver in sorted_drivers(snap, self.settings.sort_by_position, true) {
                        let active = snap.driver_active(driver.index);
                        let label = format!("#{}  {}", driver.number, driver.name);
                        let response = quick_switch_row(
                            ui,
                            label,
                            snap.car == Some(driver.index),
                            can_switch && active,
                        );
                        if !active {
                            response.on_disabled_hover_text("Inactive at the playhead");
                        } else if response.clicked() {
                            self.transport(Command::SwitchDriver(driver.raw_number));
                        }
                    }
                });
            });
            ui.allocate_ui_with_layout(size, column, |ui| {
                quick_switch_card(ui, "Cameras", |ui| {
                    let Some(snap) = snap.filter(|snap| !snap.session.cameras.is_empty()) else {
                        ui.colored_label(MUTED, "No cameras available");
                        return;
                    };
                    for camera in &snap.session.cameras {
                        if quick_switch_row(
                            ui,
                            camera.name.clone(),
                            snap.camera == Some(camera.number),
                            can_switch,
                        )
                        .clicked()
                        {
                            self.transport(Command::SwitchCamera(camera.number));
                        }
                    }
                });
            });
        });
    }
}

fn quick_switch_card(ui: &mut egui::Ui, title: &str, list: impl FnOnce(&mut egui::Ui)) {
    card(SURFACE).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ui.heading(title);
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt(title)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = COMPACT_GAP;
                list(ui);
            });
    });
}

fn quick_switch_row(
    ui: &mut egui::Ui,
    label: String,
    selected: bool,
    enabled: bool,
) -> egui::Response {
    let button = egui::Button::selectable(selected, label)
        .min_size(egui::vec2(ui.available_width(), CONTROL_HEIGHT))
        .truncate();
    ui.themed_widget(enabled, button)
}
