use eframe::egui;

#[derive(Clone, Copy)]
pub enum Icon {
    Add,
    Close,
    Desktop,
    Keyboard,
    Maximize,
    Minimize,
    Play,
    Search,
    Settings,
    ChevronLeft,
    ChevronRight,
    Edit,
}

impl Icon {
    pub fn image(self) -> egui::Image<'static> {
        let source = match self {
            Self::Add => egui::include_image!("../assets/icons/add.svg"),
            Self::Close => egui::include_image!("../assets/icons/close.svg"),
            Self::Desktop => egui::include_image!("../assets/icons/workspace.svg"),
            Self::Keyboard => egui::include_image!("../assets/icons/keyboard.svg"),
            Self::Maximize => egui::include_image!("../assets/icons/maximize.svg"),
            Self::Minimize => egui::include_image!("../assets/icons/minimize.svg"),
            Self::Play => egui::include_image!("../assets/icons/play.svg"),
            Self::Search => egui::include_image!("../assets/icons/search.svg"),
            Self::Settings => egui::include_image!("../assets/icons/settings.svg"),
            Self::ChevronLeft => egui::include_image!("../assets/icons/chevron-left.svg"),
            Self::ChevronRight => egui::include_image!("../assets/icons/chevron-right.svg"),
            Self::Edit => egui::include_image!("../assets/icons/edit.svg"),
        };
        egui::Image::new(source).fit_to_exact_size(egui::vec2(14.0, 14.0))
    }

    pub fn button(self, ui: &mut egui::Ui, tooltip: &str) -> egui::Response {
        ui.add(
            egui::Button::image(self.image())
                .image_tint_follows_text_color(true)
                .frame(false)
                .min_size(egui::vec2(28.0, 28.0)),
        )
        .on_hover_text(tooltip)
    }
}
