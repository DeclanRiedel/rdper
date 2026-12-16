use eframe::egui::{self, Color32, FontFamily, FontId, Stroke, TextStyle};

pub const MUTED: Color32 = Color32::from_gray(150);
pub const BACKGROUND: Color32 = Color32::from_rgb(18, 25, 27);
pub const SIDEBAR: Color32 = Color32::from_rgb(16, 27, 29);
pub const ACCENT: Color32 = Color32::from_rgb(0, 73, 83);
pub const ACCENT_LIGHT: Color32 = Color32::from_rgb(105, 177, 178);
pub const SURFACE: Color32 = Color32::from_rgb(24, 37, 40);
pub const SELECTED: Color32 = Color32::from_rgb(31, 44, 47);
pub const BORDER: Color32 = Color32::from_gray(48);
pub const SIDEBAR_WIDTH: f32 = 212.0;
pub const RAIL_WIDTH: f32 = 56.0;
pub const TOOLBAR_HEIGHT: f32 = 40.0;

pub fn install(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "Inter".into(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/InterVariable.ttf")).into(),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "Inter".into());
    ctx.set_fonts(fonts);
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = Color32::from_rgb(27, 38, 41);
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke.color = ACCENT_LIGHT;
    visuals.hyperlink_color = ACCENT_LIGHT;
    visuals.widgets.inactive.bg_fill = SURFACE;
    visuals.widgets.inactive.weak_bg_fill = SURFACE;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.hovered.bg_fill = SELECTED;
    visuals.widgets.hovered.weak_bg_fill = SELECTED;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_LIGHT.gamma_multiply(0.6));
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.active.fg_stroke.color = Color32::WHITE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
        &mut visuals.widgets.noninteractive,
    ] {
        widget.corner_radius = egui::CornerRadius::same(4);
    }
    visuals.window_corner_radius = egui::CornerRadius::same(4);
    visuals.menu_corner_radius = egui::CornerRadius::same(4);
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    ctx.set_visuals(visuals);
    egui_extras::install_image_loaders(ctx);
    ctx.style_mut(|style| {
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(13.0));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(12.0));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(11.0));
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::proportional(14.0));
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(8.0, 5.0);
        style.spacing.interact_size.y = 28.0;
        style.spacing.combo_width = 180.0;
        style.spacing.window_margin = egui::Margin::same(12);
    });
}
