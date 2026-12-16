use super::*;

impl App {
    pub(super) fn sidebar_width(&self) -> f32 {
        if self.sidebar_visible {
            SIDEBAR_WIDTH
        } else {
            RAIL_WIDTH
        }
    }

    pub(super) fn drawer_open(&self) -> bool {
        self.contact_drawer || self.keys.display
    }

    pub(super) fn open_contact_drawer(&mut self) {
        self.remote.release();
        self.keys.enter_remote = None;
        self.keys.remote_input = None;
        self.keys.inhibit_remote = true;
        self.keys.display = false;
        self.contact_drawer = true;
    }

    pub(super) fn close_drawer(&mut self, ctx: &egui::Context) {
        if self.contact_drawer {
            self.clear_password();
        }
        self.contact_drawer = false;
        self.keys.display = false;
        self.drawer_rect = None;
        self.focus_host = false;
        self.focus_password = false;
        self.keys.insert_mode = false;
        self.keys.editor_origin = None;
        self.keys.enter_remote = None;
        self.keys.remote_input = None;
        self.keys.inhibit_remote = true;
        self.remote.release();
        if let Some(id) = ctx.memory(|memory| memory.focused()) {
            ctx.memory_mut(|memory| memory.surrender_focus(id));
        }
        ctx.request_repaint();
    }

    pub(super) fn session_toolbar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("session_toolbar")
            .exact_height(TOOLBAR_HEIGHT)
            .frame(
                egui::Frame::new()
                    .fill(SIDEBAR)
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .stroke(egui::Stroke::new(1.0, BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let connected = self.remote.connected;
                    let title = if self.remote.session.is_some() {
                        self.remote.session_title.clone()
                    } else if self.draft.address.is_empty() {
                        "New contact".into()
                    } else {
                        self.draft.title().to_owned()
                    };
                    let right_width = if connected { 292.0 } else { 112.0 };
                    let width = (ui.available_width() - right_width).max(40.0);
                    let title = ui
                        .allocate_ui_with_layout(
                            egui::vec2(width, 28.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(RichText::new(title).size(12.0))
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                )
                            },
                        )
                        .inner;
                    if !connected {
                        title.clone().on_hover_text("Edit contact · Space c e");
                        if title.clicked() {
                            self.run_command(Command::EditContact, ctx);
                        }
                    } else {
                        title.on_hover_text(format!(
                            "{}@{}",
                            self.draft.username, self.draft.address
                        ));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.remote.session.is_some() {
                            if Icon::Close
                                .button(
                                    ui,
                                    if connected {
                                        "Disconnect · Space s x"
                                    } else {
                                        "Cancel connection"
                                    },
                                )
                                .clicked()
                            {
                                self.run_command(Command::CloseSession, ctx);
                            }
                            if connected {
                                let icon = if self.fullscreen {
                                    Icon::Minimize
                                } else {
                                    Icon::Maximize
                                };
                                if icon.button(ui, "Fullscreen · Space v m").clicked() {
                                    self.run_command(Command::ToggleFullscreen, ctx);
                                }
                                let keys = Icon::Keyboard.button(ui, "Remote keys");
                                egui::Popup::menu(&keys).show(|ui| {
                                    for command in [
                                        Command::CtrlAltDelete,
                                        Command::AltTab,
                                        Command::SuperKey,
                                        Command::Help,
                                    ] {
                                        self.command_menu_item(ui, command);
                                    }
                                });
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(format!(
                                                "{} × {}",
                                                self.remote.desktop_size[0],
                                                self.remote.desktop_size[1]
                                            ))
                                            .small(),
                                        )
                                        .frame(false)
                                        .selected(self.keys.display),
                                    )
                                    .on_hover_text("Display options · Space v d")
                                    .clicked()
                                {
                                    if self.keys.display {
                                        self.close_drawer(ctx);
                                    } else {
                                        self.run_command(Command::DisplaySettings, ctx);
                                    }
                                }
                            } else {
                                ui.spinner();
                            }
                        } else if Icon::Edit.button(ui, "Edit contact · Space c e").clicked() {
                            self.run_command(Command::EditContact, ctx);
                        }
                        let mode = if self.remote.capture {
                            "F8".to_owned()
                        } else {
                            self.keyboard_mode(ctx).to_lowercase()
                        };
                        if ui
                            .add(
                                egui::Button::new(RichText::new(mode).small().color(
                                    if self.remote.capture {
                                        ACCENT_LIGHT
                                    } else {
                                        MUTED
                                    },
                                ))
                                .frame(false),
                            )
                            .on_hover_text(if self.remote.capture {
                                "Release remote input · F8"
                            } else {
                                "Keyboard reference · ?"
                            })
                            .clicked()
                        {
                            if self.remote.capture {
                                self.remote.release();
                                self.keys.enter_remote = None;
                                self.keys.inhibit_remote = true;
                            } else {
                                self.run_command(Command::Help, ctx);
                            }
                        }
                    });
                });
            });
    }

    pub(super) fn settings_drawer(&mut self, ctx: &egui::Context) {
        if self.keys.display && self.remote.session.is_none() {
            self.keys.display = false;
        }
        if !self.drawer_open() {
            self.drawer_rect = None;
            return;
        }
        self.remote.release();
        self.keys.remote_input = None;
        self.keys.inhibit_remote = true;
        let max_width =
            (ctx.content_rect().width() - self.sidebar_width() - 180.0).clamp(280.0, 440.0);
        let mut close = false;
        let response = egui::SidePanel::right("settings_drawer")
            .default_width(360.0_f32.min(max_width))
            .min_width(280.0)
            .max_width(max_width)
            .resizable(true)
            .frame(
                egui::Frame::new()
                    .fill(SURFACE)
                    .inner_margin(16)
                    .stroke(egui::Stroke::new(1.0, BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(if self.keys.display {
                            "Display"
                        } else {
                            "Contact"
                        })
                        .size(12.0)
                        .color(MUTED),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = Icon::Close.button(ui, "Close · Esc").clicked();
                    });
                });
                ui.add_space(12.0);
                if self.keys.display {
                    egui::ScrollArea::vertical()
                        .id_salt("display_drawer")
                        .show(ui, |ui| {
                            self.display_controls(ui);
                        });
                } else {
                    self.editor(ui);
                }
            });
        self.drawer_rect = Some(response.response.rect);
        if close {
            self.close_drawer(ctx);
        }
    }

    pub(super) fn connection_preview(&mut self, ui: &mut egui::Ui) {
        let rect = ui.max_rect();
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_center_size(
                    rect.center(),
                    egui::vec2(rect.width().min(260.0), 130.0),
                ))
                .layout(egui::Layout::top_down(egui::Align::Center)),
            |ui| {
                ui.add(
                    Icon::Desktop
                        .image()
                        .fit_to_exact_size(egui::vec2(22.0, 22.0))
                        .tint(MUTED),
                );
                ui.add_space(8.0);
                if self.draft.address.is_empty() {
                    if ui.button("New contact").clicked() {
                        self.run_command(Command::NewContact, ui.ctx());
                    }
                } else {
                    ui.label(RichText::new(&self.draft.address).size(13.0))
                        .on_hover_text(&self.draft.address);
                    if !self.draft.username.is_empty() {
                        ui.label(RichText::new(&self.draft.username).small().color(MUTED));
                    }
                    ui.add_space(6.0);
                    if !self.contact_drawer
                        && ui
                            .add_enabled(
                                self.loading_password.is_none() && !self.saving_password,
                                egui::Button::image_and_text(Icon::Play.image(), "Connect")
                                    .image_tint_follows_text_color(true)
                                    .fill(ACCENT),
                            )
                            .clicked()
                    {
                        self.run_command(Command::Connect, ui.ctx());
                    }
                    if self.loading_password.is_some() {
                        ui.spinner();
                    }
                }
            },
        );
    }
}
