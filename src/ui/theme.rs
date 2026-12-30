use eframe::egui::{self, Color32, FontId, RichText, Stroke, TextStyle, Ui, style};

pub(super) const BACKGROUND: Color32 = Color32::from_rgb(0x10, 0x16, 0x23);
pub(super) const SURFACE: Color32 = Color32::from_rgb(0x1a, 0x24, 0x36);
pub(super) const CONTROL: Color32 = Color32::from_rgb(0x2a, 0x37, 0x4d);
pub(super) const BORDER: Color32 = Color32::from_rgb(0x5f, 0x71, 0x92);
pub(super) const TEXT: Color32 = Color32::from_rgb(0xee, 0xf2, 0xf8);
pub(super) const MUTED: Color32 = Color32::from_rgb(0xa9, 0xb6, 0xcc);
pub(super) const ACCENT: Color32 = Color32::from_rgb(0x2f, 0x6f, 0xe0);
pub(super) const FOCUS: Color32 = Color32::from_rgb(0x8f, 0xd0, 0xff);
pub(super) const OK: Color32 = Color32::from_rgb(0x5f, 0xd3, 0x9a);
pub(super) const WARN: Color32 = Color32::from_rgb(0xf2, 0xb8, 0x4b);
pub(super) const ERROR: Color32 = Color32::from_rgb(0xff, 0x7b, 0x86);
pub(super) const RECORD: Color32 = Color32::from_rgb(0xb4, 0x23, 0x3c);
pub(super) const ON_ACCENT: Color32 = Color32::WHITE;

pub(super) const BODY: f32 = 14.0;
pub(super) const SMALL: f32 = 12.0;
const HEADING: f32 = 17.0;
pub(super) const GAP: f32 = 8.0;
pub(super) const COMPACT_GAP: f32 = 4.0;
pub(super) const CONTROL_HEIGHT: f32 = 28.0;
pub(super) const RADIUS: u8 = 4;
const PANEL_PADDING: i8 = 12;
pub(super) const WORKSPACE_MARGIN: egui::Margin = egui::Margin::same(PANEL_PADDING);
pub(super) const HEADER_MARGIN: egui::Margin = egui::Margin::symmetric(PANEL_PADDING, 8);
pub(super) const STATUS_MARGIN: egui::Margin = egui::Margin::symmetric(PANEL_PADDING, 4);
pub(super) const TRANSPORT_MARGIN: egui::Margin = egui::Margin::symmetric(8, 4);
pub(super) const FOCUS_OUTLINE: Stroke = Stroke {
    width: 2.0,
    color: FOCUS,
};

pub(super) fn install(ctx: &egui::Context) {
    let hover_fill = CONTROL.lerp_to_gamma(FOCUS, 0.12);
    let mut visuals = egui::Visuals::dark();
    visuals.widgets = style::Widgets {
        noninteractive: widget(SURFACE, TEXT, Stroke::new(1.0, BORDER)),
        inactive: widget(CONTROL, TEXT, Stroke::new(1.0, BORDER)),
        hovered: widget(hover_fill, TEXT, Stroke::new(1.0, FOCUS)),
        active: widget(CONTROL, TEXT, FOCUS_OUTLINE),
        open: widget(hover_fill, TEXT, FOCUS_OUTLINE),
    };
    visuals.selection = style::Selection {
        bg_fill: ACCENT,
        stroke: Stroke::new(1.0, ON_ACCENT),
    };
    visuals.weak_text_color = Some(MUTED);
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = SURFACE;
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.window_corner_radius = RADIUS.into();
    visuals.menu_corner_radius = RADIUS.into();
    visuals.extreme_bg_color = BACKGROUND;
    visuals.text_edit_bg_color = Some(CONTROL);
    visuals.faint_bg_color = SURFACE;
    visuals.code_bg_color = CONTROL;
    visuals.hyperlink_color = FOCUS;
    visuals.warn_fg_color = WARN;
    visuals.error_fg_color = ERROR;
    visuals.text_cursor.stroke = FOCUS_OUTLINE;
    // Disabled widgets get explicit colors in ThemeUi, so egui needn't fade them further.
    visuals.disabled_alpha = 1.0;

    let mut style = egui::Style {
        visuals,
        text_styles: [
            (TextStyle::Small, FontId::proportional(SMALL)),
            (TextStyle::Body, FontId::proportional(BODY)),
            (TextStyle::Button, FontId::proportional(BODY)),
            (TextStyle::Heading, FontId::proportional(HEADING)),
            (TextStyle::Monospace, FontId::monospace(BODY)),
        ]
        .into(),
        ..Default::default()
    };
    style.spacing.item_spacing = egui::Vec2::splat(GAP);
    style.spacing.button_padding = egui::vec2(GAP, COMPACT_GAP);
    style.spacing.interact_size.y = CONTROL_HEIGHT;
    style.spacing.window_margin = WORKSPACE_MARGIN;
    style.spacing.menu_margin = egui::Margin::same(8);

    ctx.set_theme(egui::Theme::Dark);
    ctx.set_style_of(egui::Theme::Dark, style);
    #[cfg(windows)]
    {
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
        install_segoe_ui(ctx);
    }
}

#[cfg(windows)]
fn install_segoe_ui(ctx: &egui::Context) {
    let Some(windows) = std::env::var_os("SystemRoot") else {
        return;
    };
    let path = std::path::PathBuf::from(windows)
        .join("Fonts")
        .join("segoeui.ttf");
    if let Ok(data) = std::fs::read(path) {
        let mut fonts = egui::FontDefinitions::default();
        let name = "Segoe UI";
        fonts
            .font_data
            .insert(name.into(), egui::FontData::from_owned(data).into());
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, name.into());
        ctx.set_fonts(fonts);
    }
}

fn widget(fill: Color32, text: Color32, outline: Stroke) -> style::WidgetVisuals {
    style::WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: outline,
        fg_stroke: Stroke::new(1.0, text),
        corner_radius: RADIUS.into(),
        expansion: 0.0,
    }
}

fn disabled_visuals(ui: &mut Ui) {
    let disabled = widget(SURFACE, MUTED, Stroke::new(1.0, BORDER));
    let visuals = ui.visuals_mut();
    visuals.widgets = style::Widgets {
        noninteractive: disabled,
        inactive: disabled,
        hovered: disabled,
        active: disabled,
        open: disabled,
    };
    visuals.selection.bg_fill = SURFACE;
    visuals.selection.stroke = disabled.fg_stroke;
    visuals.text_edit_bg_color = Some(SURFACE);
}

pub(super) trait ThemeUi {
    fn themed_widget(&mut self, enabled: bool, widget: impl egui::Widget) -> egui::Response;
    fn themed_section<R>(
        &mut self,
        enabled: bool,
        contents: impl FnOnce(&mut Ui) -> R,
    ) -> egui::InnerResponse<R>;
}

impl ThemeUi for Ui {
    fn themed_widget(&mut self, enabled: bool, widget: impl egui::Widget) -> egui::Response {
        if enabled || !self.is_enabled() {
            return self.add(widget);
        }
        let style = self.style().clone();
        disabled_visuals(self);
        let response = self.add_enabled(false, widget);
        self.set_style(style);
        response
    }

    fn themed_section<R>(
        &mut self,
        enabled: bool,
        contents: impl FnOnce(&mut Ui) -> R,
    ) -> egui::InnerResponse<R> {
        self.scope(|ui| {
            if !enabled && ui.is_enabled() {
                disabled_visuals(ui);
                ui.disable();
            }
            contents(ui)
        })
    }
}

pub(super) fn panel_frame(color: Color32, margin: egui::Margin) -> egui::Frame {
    egui::Frame::new().fill(color).inner_margin(margin)
}

pub(super) fn card(color: Color32) -> egui::Frame {
    panel_frame(color, WORKSPACE_MARGIN)
        .corner_radius(RADIUS)
        .stroke(Stroke::new(1.0, BORDER))
}

pub(super) fn accent_button(text: &str, tint: Color32, enabled: bool) -> egui::Button<'_> {
    let label = RichText::new(text).strong();
    if enabled {
        egui::Button::new(label.color(ON_ACCENT)).fill(tint)
    } else {
        egui::Button::new(label.color(MUTED))
    }
}

pub(super) fn primary(ui: &mut Ui, text: &str, enabled: bool) -> egui::Response {
    ui.themed_widget(
        enabled,
        accent_button(text, ACCENT, enabled && ui.is_enabled()),
    )
}

pub(super) fn tab_button(
    ui: &mut Ui,
    label: &str,
    selected: bool,
    enabled: bool,
) -> egui::Response {
    let text_width = ui.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(label.to_owned(), FontId::proportional(BODY), TEXT)
            .size()
            .x
    });
    let response = ui.themed_widget(
        enabled,
        egui::Button::new(label)
            .frame(false)
            .min_size(egui::vec2(text_width + GAP * 2.0, CONTROL_HEIGHT)),
    );
    let rect = response.rect;
    if response.has_focus() {
        ui.painter()
            .rect_stroke(rect, RADIUS, FOCUS_OUTLINE, egui::StrokeKind::Inside);
    }
    if selected {
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 1.0,
            Stroke::new(2.0, ACCENT),
        );
    }
    response
}

pub(super) fn text_field(text: &mut dyn egui::TextBuffer) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text).min_size(egui::vec2(0.0, CONTROL_HEIGHT))
}

pub(super) fn badge(ui: &mut Ui, label: &str, tint: Color32) {
    egui::Frame::new()
        .fill(tint.gamma_multiply(0.10))
        .stroke(Stroke::new(1.0, tint.gamma_multiply(0.55)))
        .corner_radius(RADIUS)
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(label).small().strong().color(tint));
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_and_dark_system_preferences_render_the_same_controls() {
        fn paint(system_theme: egui::Theme) -> Vec<egui::epaint::ClippedShape> {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                system_theme: Some(system_theme),
                ..Default::default()
            };
            let _ = ctx.run(input.clone(), |_| {});
            install(&ctx);
            ctx.run(input, |ctx| {
                assert_eq!(ctx.system_theme(), Some(system_theme));
                assert_eq!(ctx.theme(), egui::Theme::Dark);
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.heading("Recording Integration");
                    let _ = ui.add(egui::Button::selectable(true, "Sequence"));
                    let _ = ui.checkbox(&mut true, "Show replay navigation");
                    let _ = ui.radio(true, "OBS Studio");
                    assert!(
                        ui.add(text_field(&mut "Replay".to_owned())).rect.height()
                            >= CONTROL_HEIGHT
                    );
                    let _ = primary(ui, "Stop Recording", false);
                });
            })
            .shapes
        }

        let light = paint(egui::Theme::Light);
        assert!(!light.is_empty());
        assert_eq!(light, paint(egui::Theme::Dark));
    }

    #[test]
    fn disabled_controls_use_muted_surface_and_preserve_the_surrounding_style() {
        egui::__run_test_ui(|ui| {
            install(ui.ctx());
            ui.set_style(ui.ctx().style());
            ui.themed_section(false, |ui| {
                assert!(!ui.is_enabled());
                assert_eq!(ui.visuals().widgets.inactive.weak_bg_fill, SURFACE);
                assert_eq!(ui.visuals().widgets.inactive.text_color(), MUTED);
                assert_eq!(ui.visuals().text_edit_bg_color, Some(SURFACE));
                assert_eq!(ui.opacity(), 1.0);
            });
            let response = ui.themed_widget(false, egui::Button::new("Stop Recording"));
            assert!(!response.enabled());
            assert!(ui.is_enabled());
            assert_eq!(ui.visuals().widgets.inactive.weak_bg_fill, CONTROL);
            assert_eq!(ui.visuals().widgets.inactive.text_color(), TEXT);
        });
    }
}
