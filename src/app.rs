use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use eframe::egui::{self, Color32, RichText};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    config::{
        DisplayMode, KeyboardLayout, Profile, RESOLUTIONS, Security, Settings, Store,
        check_loaded_settings, normalized_size,
    },
    credentials::{Reply as CredentialReply, Worker as CredentialWorker},
    diagnostics::Failure,
    icons::Icon,
    input::Input,
    session::{RemoteCursor, Session},
};

mod chrome;
mod contact_actions;
mod desktop;
mod keyboard;
mod trust;
use crate::commands::Command;
use desktop::Desktop;
use keyboard::Keyboard;

const MAX_SESSIONS: usize = 8;

use crate::appearance::{
    ACCENT, ACCENT_LIGHT, BACKGROUND, BORDER, MUTED, RAIL_WIDTH, SELECTED, SIDEBAR, SIDEBAR_WIDTH,
    SURFACE, TOOLBAR_HEIGHT,
};

pub struct App {
    keys: Keyboard,
    remote: Desktop,
    background: Vec<Desktop>,
    settings: Settings,
    store: Option<Store>,
    storage_error: Option<String>,
    draft: Profile,
    password: Zeroizing<String>,
    search: String,
    notice: Option<String>,
    failure: Option<Failure>,
    trust_open: bool,
    trust_endpoint: Option<String>,
    delete_id: Option<Uuid>,
    fullscreen: bool,
    options_open: bool,
    contact_drawer: bool,
    drawer_rect: Option<egui::Rect>,
    focus_host: bool,
    focus_password: bool,
    credentials: CredentialWorker,
    credential_revision: u64,
    loading_password: Option<(Uuid, u64)>,
    saving_password: bool,
    pending_delete: Option<Uuid>,
    sidebar_visible: bool,
    pending_reconnect: bool,
    password_updated: Instant,
    focus_search: bool,
    import_path: Option<String>,
    import_result: Option<std::sync::mpsc::Receiver<Result<Vec<Profile>, String>>>,
    last_contact_click: Option<(Uuid, Instant)>,
    export_path: Option<String>,
    export_result: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self::load(&cc.egui_ctx, Store::new())
    }

    fn load(ctx: &egui::Context, store: Result<Store>) -> Self {
        crate::appearance::install(ctx);
        let (store, settings, storage_error) = match store {
            Ok(store) => match store.load().and_then(|settings| {
                check_loaded_settings(&settings)?;
                Ok(settings)
            }) {
                Ok(settings) => (Some(store), settings, None),
                Err(error) => (Some(store), Settings::default(), Some(format!("{error:#}"))),
            },
            Err(error) => (None, Settings::default(), Some(format!("{error:#}"))),
        };
        let mut initial_contacts = settings.connections.clone();
        crate::contacts::sort(&mut initial_contacts, settings.contact_sort);
        let contact_drawer = initial_contacts.is_empty();
        let draft = initial_contacts.into_iter().next().unwrap_or_default();
        Self {
            keys: Keyboard::default(),
            remote: Desktop::default(),
            background: Vec::new(),
            settings,
            store,
            storage_error,
            draft,
            password: Zeroizing::new(String::new()),
            search: String::new(),
            notice: None,
            failure: None,
            trust_open: false,
            trust_endpoint: None,
            delete_id: None,
            fullscreen: false,
            options_open: false,
            contact_drawer,
            drawer_rect: None,
            focus_host: false,
            focus_password: false,
            credentials: CredentialWorker::new(ctx.clone()),
            credential_revision: 0,
            loading_password: None,
            saving_password: false,
            pending_delete: None,
            sidebar_visible: true,
            pending_reconnect: false,
            password_updated: Instant::now(),
            focus_search: false,
            import_path: None,
            import_result: None,
            last_contact_click: None,
            export_path: None,
            export_result: None,
        }
    }

    fn persist(&self) -> Result<()> {
        anyhow::ensure!(
            self.storage_error.is_none(),
            "Saving is disabled because the existing configuration could not be loaded. Fix the file and restart rdper."
        );
        self.store
            .as_ref()
            .context("Configuration storage is unavailable.")?
            .save(&self.settings)
    }

    fn clear_password(&mut self) {
        self.password = Zeroizing::new(String::new());
        self.credential_revision = self.credential_revision.wrapping_add(1);
        self.loading_password = None;
        self.pending_reconnect = false;
    }

    fn load_password(&mut self) {
        self.failure = None;
        self.clear_password();
        if self.draft.remember_password {
            let token = (self.draft.id, self.credential_revision);
            match self.credentials.load(self.draft.clone(), token.1) {
                Ok(()) => self.loading_password = Some(token),
                Err(error) => {
                    self.notice = Some(error);
                    self.failure = Some(Failure::Vault);
                }
            }
        }
    }

    fn expire_password(&mut self, now: Instant, focused: bool) {
        if !self.password.is_empty()
            && (!focused || now.duration_since(self.password_updated) >= Duration::from_secs(60))
        {
            self.clear_password();
        }
    }

    fn save_profile(&mut self) -> bool {
        if let Err(error) = self.draft.validate() {
            self.notice = Some(error.to_string());
            return false;
        }
        let [width, height] = normalized_size(self.draft.width, self.draft.height);
        self.draft.width = width;
        self.draft.height = height;
        let previous_profile = self
            .settings
            .connections
            .iter()
            .find(|profile| profile.id == self.draft.id)
            .cloned();
        let previous = self.settings.connections.clone();
        if let Some(profile) = self
            .settings
            .connections
            .iter_mut()
            .find(|profile| profile.id == self.draft.id)
        {
            *profile = self.draft.clone();
        } else {
            self.settings.connections.push(self.draft.clone());
        }
        match self.persist() {
            Ok(()) => {
                self.notice = None;
                self.failure = None;
                match self.credentials.save(
                    self.draft.clone(),
                    previous_profile,
                    self.password.clone(),
                ) {
                    Ok(()) => self.saving_password = true,
                    Err(error) => {
                        self.notice = Some(error);
                        self.failure = Some(Failure::Vault);
                    }
                }
                true
            }
            Err(error) => {
                self.settings.connections = previous;
                self.notice = Some(format!("{error:#}"));
                false
            }
        }
    }

    fn connect(&mut self, ctx: &egui::Context) {
        if self.remote.session.is_some() {
            return;
        }
        if self.background.len() >= MAX_SESSIONS {
            self.notice = Some("Close a connection before opening another (limit 8).".into());
            return;
        }
        if self.loading_password.is_some() || self.saving_password {
            return;
        }
        if self.draft.display_mode == DisplayMode::Resize {
            let area = ctx.content_rect().size()
                - egui::vec2(self.sidebar_width() + 16.0, TOOLBAR_HEIGHT + 16.0);
            let size = normalized_size(
                (area.x * ctx.pixels_per_point()).max(0.0) as u16,
                (area.y * ctx.pixels_per_point()).max(0.0) as u16,
            );
            self.draft.width = size[0];
            self.draft.height = size[1];
        }
        let endpoint = match self.draft.validate() {
            Ok(endpoint) => endpoint,
            Err(error) => {
                self.notice = Some(error.to_string());
                return;
            }
        };
        if self.storage_error.is_some() || self.store.is_none() {
            self.notice = Some("Saving is disabled. Fix configuration and restart.".into());
            return;
        }
        if self.password.is_empty() {
            if self.draft.remember_password {
                self.load_password();
                self.pending_reconnect = self.loading_password.is_some();
            } else {
                self.notice = Some("Enter a password.".into());
                self.focus_password = true;
            }
            return;
        }
        if !self.save_profile() {
            return;
        }
        let password = std::mem::replace(&mut self.password, Zeroizing::new(String::new()));
        match Session::start(
            self.draft.clone(),
            password,
            self.settings.certificates.get(&endpoint.key()).cloned(),
            ctx.clone(),
        ) {
            Ok(session) => {
                self.failure = None;
                self.remote = Desktop::default();
                self.remote.session = Some(session);
                self.contact_drawer = false;
                self.keys.display = false;
                self.remote.session_title = self.draft.title().to_owned();
                self.remote.active_profile = Some(self.draft.clone());
                self.remote.reveal_active = true;
                self.remote.resize_ready = false;
                self.remote.resize_candidate = None;
                self.remote.last_resize = None;
                self.remote.status = "Connecting…".into();
                self.notice = None;
                self.remote.texture = None;
                self.remote.connected = false;
                self.remote.capture = false;
                self.remote.input = Input::default();
            }
            Err(_) => {
                self.notice = Some(Failure::Worker.to_string());
                self.failure = Some(Failure::Worker);
            }
        }
    }

    fn disconnect(&mut self) {
        self.keys.remote_input = None;
        self.keys.enter_remote = None;
        self.remote.release();
        self.remote = Desktop::default();
        self.last_contact_click = None;
    }

    fn send(&mut self, events: Vec<ironrdp::pdu::input::fast_path::FastPathInputEvent>) {
        if let Some(session) = &self.remote.session
            && let Err(error) = session.send(events)
        {
            let _ = error;
            self.notice = Some(Failure::Input.to_string());
            self.failure = Some(Failure::Input);
            self.disconnect();
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(result) = self
            .import_result
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            self.import_result = None;
            match result {
                Ok(profiles) => {
                    let previous = self.settings.connections.clone();
                    let count = crate::import::merge(&mut self.settings.connections, profiles);
                    match self.persist() {
                        Ok(()) => {
                            self.import_path = None;
                            self.notice = Some(format!(
                                "Imported {count} contacts. Enter passwords when connecting."
                            ));
                        }
                        Err(error) => {
                            self.settings.connections = previous;
                            self.notice = Some(format!("{error:#}"));
                        }
                    }
                }
                Err(error) => self.notice = Some(error),
            }
        }
        let credential_replies: Vec<_> = self.credentials.replies.try_iter().collect();
        for reply in credential_replies {
            match reply {
                CredentialReply::Loaded {
                    id,
                    revision,
                    result,
                } => {
                    if self.loading_password == Some((id, revision)) {
                        self.loading_password = None;
                        let reconnect = std::mem::take(&mut self.pending_reconnect);
                        if self.draft.id == id
                            && self.credential_revision == revision
                            && self.remote.session.is_none()
                        {
                            match result {
                                Ok(Some(password)) => {
                                    self.failure = None;
                                    self.password = password;
                                    self.password_updated = Instant::now();
                                    if reconnect {
                                        if self.password.is_empty() {
                                            self.notice = Some(
                                                "Saved password is empty. Enter a password.".into(),
                                            );
                                        } else {
                                            self.connect(ctx);
                                        }
                                    }
                                }
                                Ok(None) => {
                                    self.focus_password = true;
                                    if reconnect {
                                        self.notice = Some(
                                            "No saved password. Enter a password to connect."
                                                .into(),
                                        );
                                    }
                                }
                                Err(error) => {
                                    self.notice = Some(error);
                                    self.failure = Some(Failure::Vault);
                                }
                            }
                        }
                    }
                }
                CredentialReply::Saved { id, result } => {
                    self.saving_password = false;
                    if let Err(error) = result {
                        self.notice = Some(format!("Contact saved; {error}"));
                        self.failure = Some(Failure::Vault);
                    } else if self.draft.id == id && self.remote.session.is_none() {
                        if self.draft.remember_password {
                            self.clear_password();
                        }
                        self.notice = None;
                        self.failure = None;
                    }
                }
                CredentialReply::Forgotten { id, result } => {
                    if self.pending_delete == Some(id) {
                        self.pending_delete = None;
                        match result {
                            Err(error) => self.notice = Some(error),
                            Ok(()) => {
                                let previous = self.settings.connections.clone();
                                self.settings.connections.retain(|profile| profile.id != id);
                                if let Err(error) = self.persist() {
                                    self.settings.connections = previous;
                                    self.notice = Some(format!("{error:#}"));
                                } else {
                                    if self.draft.id == id {
                                        self.draft = Profile::default();
                                        self.clear_password();
                                        self.focus_host = true;
                                    }
                                    self.delete_id = None;
                                    self.notice = None;
                                }
                            }
                        }
                    }
                }
            }
        }
        let remote_owned_input = self.remote.capture;
        self.remote.poll(ctx, true);
        if remote_owned_input && !self.remote.connected {
            self.keys.interrupted_frame = true;
            if self.remote.session.is_some() {
                self.keys.enter_remote = self
                    .remote
                    .active_profile
                    .as_ref()
                    .map(|profile| profile.id);
            }
        }
        for desktop in &mut self.background {
            desktop.poll(ctx, false);
        }
        let mut recent = Vec::new();
        for desktop in std::iter::once(&mut self.remote).chain(self.background.iter_mut()) {
            if std::mem::take(&mut desktop.first_connected)
                && let Some(profile) = &desktop.active_profile
            {
                recent.push(profile.id);
            }
        }
        if !recent.is_empty() {
            self.mark_recent(&recent);
        }
        if self.remote.session.is_none() && self.loading_password.is_none() {
            self.keys.enter_remote = None;
        }
        if let Some(result) = self
            .export_result
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            self.export_result = None;
            match result {
                Ok(()) => {
                    self.export_path = None;
                    self.notice =
                        Some("Contacts exported without passwords or certificate trust.".into());
                }
                Err(error) => self.notice = Some(error),
            }
        }
    }

    fn park_current(&mut self) {
        self.remote.release();
        let previous = std::mem::take(&mut self.remote);
        if previous.active_profile.is_some()
            && (previous.session.is_some() || previous.notice.is_some())
        {
            self.background.push(previous);
        }
    }

    fn select_contact(&mut self, profile: Profile) {
        self.keys.leader.cancel();
        self.keys.remote_input = None;
        self.keys.origin = None;
        self.keys.enter_remote = None;
        self.keys.search_origin = None;
        self.keys.display = false;
        self.keys.pending_g = false;
        self.keys.insert_mode = false;
        self.keys.editor_origin = None;
        if self.remote.active_profile.as_ref().map(|p| p.id) != Some(profile.id) {
            self.park_current();
            if let Some(index) = self.background.iter().position(|desktop| {
                desktop.active_profile.as_ref().map(|p| p.id) == Some(profile.id)
            }) {
                self.remote = self.background.swap_remove(index);
            }
        }
        if self.remote.session.is_some() {
            self.contact_drawer = false;
        }
        self.draft = profile;
        self.clear_password();
        self.notice = None;
        self.failure = None;
        self.focus_host = false;
        self.focus_password = false;
    }

    fn start_import(&mut self, paths: Vec<std::path::PathBuf>) {
        if self.import_result.is_some() || self.storage_error.is_some() || paths.len() > 1000 {
            return;
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let result = std::thread::Builder::new()
            .name("rdper-import".into())
            .spawn(move || {
                let result = (|| -> Result<Vec<Profile>> {
                    let mut profiles = Vec::new();
                    for path in paths {
                        profiles.extend(
                            if path
                                .extension()
                                .is_some_and(|extension| extension == "json")
                            {
                                crate::contacts::read(&path)?
                            } else {
                                crate::import::read(&path)?
                            },
                        );
                        anyhow::ensure!(
                            profiles.len() <= 1000,
                            "Import at most 1000 contacts at a time."
                        );
                    }
                    Ok(profiles)
                })()
                .map_err(|error| format!("{error:#}"));
                let _ = tx.send(result);
            });
        match result {
            Ok(_) => self.import_result = Some(rx),
            Err(_) => self.notice = Some("Could not start import.".into()),
        }
    }

    fn import_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut path) = self.import_path.clone() else {
            return;
        };
        egui::Modal::new(egui::Id::new("import_contacts")).show(ctx, |ui| {
            ui.label("Remmina file or folder, or rdper contacts JSON");
            ui.add(egui::TextEdit::singleline(&mut path).desired_width(420.0));
            self.import_path = Some(path.clone());
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        self.import_result.is_none(),
                        egui::Button::new("Import").fill(ACCENT),
                    )
                    .clicked()
                {
                    self.start_import(vec![path.into()]);
                }
                if ui.button("Cancel").clicked() {
                    self.import_path = None;
                }
                if self.import_result.is_some() {
                    ui.spinner();
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
            });
        });
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("connections")
            .exact_width(self.sidebar_width())
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(SIDEBAR)
                    .inner_margin(8)
                    .stroke(egui::Stroke::new(1.0, BORDER)),
            )
            .show(ctx, |ui| {
                if self.sidebar_visible {
                    ui.horizontal(|ui| {
                        ui.add(Icon::Search.image().tint(MUTED));
                        let width = (ui.available_width() - 72.0).max(40.0);
                        let search = ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .id(egui::Id::new("contact_search"))
                                .hint_text("Filter")
                                .frame(false)
                                .desired_width(width),
                        );
                        if self.focus_search {
                            search.request_focus();
                            self.focus_search = false;
                        }
                        if search.has_focus()
                            || (search.lost_focus()
                                && ui.input(|input| input.key_pressed(egui::Key::Enter)))
                        {
                            let mut matches: Vec<_> = self
                                .settings
                                .connections
                                .iter()
                                .filter(|profile| {
                                    format!(
                                        "{} {} {}",
                                        profile.name, profile.address, profile.username
                                    )
                                    .to_lowercase()
                                    .contains(&self.search.to_lowercase())
                                })
                                .cloned()
                                .collect();
                            crate::contacts::sort(&mut matches, self.settings.contact_sort);
                            if !matches.is_empty() {
                                let current = matches.iter().position(|p| p.id == self.draft.id);
                                let direction = ui.input(|input| {
                                    if input.key_pressed(egui::Key::ArrowDown) {
                                        1
                                    } else if input.key_pressed(egui::Key::ArrowUp) {
                                        -1
                                    } else {
                                        0
                                    }
                                });
                                if direction != 0 {
                                    let index = match (current, direction) {
                                        (Some(index), 1) => (index + 1) % matches.len(),
                                        (Some(index), _) => {
                                            (index + matches.len() - 1) % matches.len()
                                        }
                                        (None, _) => 0,
                                    };
                                    self.select_contact(matches[index].clone());
                                    self.focus_password = false;
                                }
                                if ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                                    self.select_contact(matches[current.unwrap_or(0)].clone());
                                    self.connect(ctx);
                                }
                            }
                        }
                        if ui
                            .add(egui::Button::image(Icon::Add.image()).frame(false))
                            .on_hover_text("New connection")
                            .clicked()
                        {
                            self.run_command(Command::NewContact, ctx);
                        }
                        let menu = Icon::Settings.button(ui, "Contacts");
                        egui::Popup::menu(&menu).show(|ui| {
                            for command in [
                                Command::ImportContacts,
                                Command::ExportContacts,
                                Command::ServerTrust,
                            ] {
                                self.command_menu_item(ui, command);
                            }
                            ui.separator();
                            for command in [Command::SortName, Command::SortRecent] {
                                self.command_menu_item(ui, command);
                            }
                        });
                    });
                } else {
                    ui.vertical_centered(|ui| {
                        if Icon::Search.button(ui, "Find contacts · /").clicked() {
                            self.run_command(Command::FindContacts, ctx);
                        }
                        if Icon::Add.button(ui, "New contact · Space c n").clicked() {
                            self.run_command(Command::NewContact, ctx);
                        }
                    });
                }
                ui.add_space(8.0);
                let query = self.search.to_lowercase();
                let mut profiles: Vec<_> = self
                    .settings
                    .connections
                    .iter()
                    .filter(|profile| {
                        format!("{} {} {}", profile.name, profile.address, profile.username)
                            .to_lowercase()
                            .contains(&query)
                            || self
                                .remote
                                .active_profile
                                .as_ref()
                                .is_some_and(|active| active.id == profile.id)
                            || self.background.iter().any(|desktop| {
                                desktop.active_profile.as_ref().map(|p| p.id) == Some(profile.id)
                            })
                    })
                    .cloned()
                    .collect();
                crate::contacts::sort(&mut profiles, self.settings.contact_sort);
                egui::ScrollArea::vertical()
                    .max_height((ui.available_height() - 40.0).max(0.0))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if profiles.is_empty() && !query.is_empty() {
                            ui.label(RichText::new("No matches").small().color(MUTED));
                        }
                        for profile in profiles {
                            let active = self
                                .remote
                                .active_profile
                                .as_ref()
                                .is_some_and(|active| active.id == profile.id);
                            let selected = active || self.draft.id == profile.id;
                            let live = self.background.iter().find(|desktop| {
                                desktop
                                    .active_profile
                                    .as_ref()
                                    .is_some_and(|p| p.id == profile.id)
                            });
                            let live_session = live.is_some_and(|d| d.session.is_some());
                            let has_live = live.is_some();
                            let indicator = if live.is_some_and(|d| d.certificate.is_some()) {
                                "? "
                            } else if live.is_some_and(|d| d.connected) {
                                "● "
                            } else if live.is_some_and(|d| d.session.is_some()) {
                                "◌ "
                            } else if live.is_some_and(|d| d.notice.is_some()) {
                                "! "
                            } else {
                                ""
                            };
                            let response = ui
                                .push_id(profile.id, |ui| {
                                    let color = if active && self.remote.connected {
                                        Color32::WHITE
                                    } else {
                                        ui.visuals().text_color()
                                    };
                                    let initials: String = profile
                                        .title()
                                        .chars()
                                        .filter(|character| !character.is_whitespace())
                                        .take(2)
                                        .flat_map(char::to_uppercase)
                                        .collect();
                                    let mut button = egui::Button::new(if self.sidebar_visible {
                                        String::new()
                                    } else {
                                        initials
                                    })
                                    .selected(selected)
                                    .stroke(egui::Stroke::NONE)
                                    .min_size(egui::vec2(ui.available_width(), 32.0));
                                    if selected {
                                        button = button.fill(if active && self.remote.connected {
                                            ACCENT
                                        } else {
                                            SELECTED
                                        });
                                    } else {
                                        button = button.frame_when_inactive(false);
                                    }
                                    let response = ui.add(button);
                                    response.widget_info(|| {
                                        egui::WidgetInfo::selected(
                                            egui::WidgetType::SelectableLabel,
                                            ui.is_enabled(),
                                            selected,
                                            profile.title(),
                                        )
                                    });
                                    if self.sidebar_visible {
                                        Icon::Desktop.image().tint(color).paint_at(
                                            ui,
                                            egui::Rect::from_center_size(
                                                egui::pos2(
                                                    response.rect.left() + 15.0,
                                                    response.rect.center().y,
                                                ),
                                                egui::vec2(14.0, 14.0),
                                            ),
                                        );
                                        let text = format!(
                                            "{indicator}{}{}",
                                            if profile.favorite { "★ " } else { "" },
                                            profile.title()
                                        );
                                        let mut job = egui::text::LayoutJob::simple(
                                            text,
                                            egui::FontId::proportional(13.0),
                                            color,
                                            (response.rect.width() - 40.0).max(0.0),
                                        );
                                        job.wrap.max_rows = 1;
                                        job.wrap.break_anywhere = true;
                                        let galley = ui.painter().layout_job(job);
                                        ui.painter()
                                            .with_clip_rect(response.rect.shrink(3.0))
                                            .galley(
                                                egui::pos2(
                                                    response.rect.left() + 31.0,
                                                    response.rect.center().y
                                                        - galley.size().y / 2.0,
                                                ),
                                                galley,
                                                color,
                                            );
                                    } else if live.is_some_and(|desktop| desktop.connected) {
                                        ui.painter().circle_filled(
                                            response.rect.right_top() + egui::vec2(-5.0, 5.0),
                                            2.5,
                                            ACCENT_LIGHT,
                                        );
                                    }
                                    response
                                })
                                .inner
                                .on_hover_text(format!(
                                    "{}\n{}@{}",
                                    profile.title(),
                                    profile.username,
                                    profile.address
                                ));
                            if active && self.remote.reveal_active {
                                response.scroll_to_me(Some(egui::Align::Center));
                            }
                            if response.clicked() {
                                let now = Instant::now();
                                let repeated = self.last_contact_click.is_some_and(|(id, at)| {
                                    id == profile.id
                                        && now.duration_since(at) < Duration::from_millis(400)
                                });
                                self.select_contact(profile.clone());
                                self.last_contact_click = Some((profile.id, now));
                                if repeated
                                    || response.double_clicked()
                                    || (response.has_focus()
                                        && ui.input(|input| input.key_pressed(egui::Key::Enter)))
                                {
                                    self.connect(ctx);
                                }
                            }
                            response.context_menu(|ui| {
                                if ui.button("Server trust…").clicked() {
                                    self.show_trust(
                                        crate::config::Endpoint::parse(&profile.address)
                                            .ok()
                                            .map(|endpoint| endpoint.key()),
                                    );
                                    ui.close();
                                }
                                if ui
                                    .button(if profile.favorite {
                                        "Unfavorite"
                                    } else {
                                        "Favorite"
                                    })
                                    .clicked()
                                {
                                    self.toggle_favorite(profile.id);
                                    ui.close();
                                }
                                if ui
                                    .button(if active || live_session {
                                        "Switch"
                                    } else {
                                        "Connect"
                                    })
                                    .clicked()
                                {
                                    self.select_contact(profile.clone());
                                    self.connect(ctx);
                                    ui.close();
                                }
                                if (active || has_live) && ui.button("Close connection").clicked() {
                                    if active {
                                        self.disconnect();
                                    } else {
                                        self.background.retain(|desktop| {
                                            desktop.active_profile.as_ref().map(|p| p.id)
                                                != Some(profile.id)
                                        });
                                    }
                                    ui.close();
                                }
                                if ui.button("Duplicate").clicked() {
                                    self.select_contact(profile.duplicate());
                                    self.save_profile();
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(!active && !has_live, egui::Button::new("Delete"))
                                    .clicked()
                                {
                                    self.delete_id = Some(profile.id);
                                    ui.close();
                                }
                            });
                        }
                    });
                ui.add_space((ui.available_height() - 28.0).max(0.0));
                ui.horizontal(|ui| {
                    let icon = if self.sidebar_visible {
                        Icon::ChevronLeft
                    } else {
                        Icon::ChevronRight
                    };
                    if icon
                        .button(
                            ui,
                            if self.sidebar_visible {
                                "Collapse contacts · Space v s"
                            } else {
                                "Expand contacts · Space v s"
                            },
                        )
                        .clicked()
                    {
                        self.run_command(Command::ToggleSidebar, ctx);
                    }
                });
            });
        self.remote.reveal_active = false;
    }

    fn modal_open(&self) -> bool {
        self.import_path.is_some()
            || self.export_path.is_some()
            || self.delete_id.is_some()
            || self.trust_open
            || self.remote.certificate.is_some()
            || self.keys.palette.is_some()
            || self.keys.help
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let saved = self
            .settings
            .connections
            .iter()
            .any(|profile| profile.id == self.draft.id);
        let mut connect_enter = false;
        egui::ScrollArea::vertical().max_height((ui.available_height()-44.0).max(80.0)).id_salt("contact_drawer").show(ui, |ui| {
            let field_width = (ui.available_width() - 88.0).max(120.0);
            ui.style_mut().spacing.text_edit_width = field_width;
            ui.style_mut().spacing.combo_width = field_width;
            egui::Grid::new("connection_form")
                .num_columns(2)
                .min_col_width(76.0)
                .spacing(egui::vec2(12.0, 10.0))
                .show(ui, |ui| {
                    let host = field(ui, "Host", &mut self.draft.address, "server:3389");
                    if host.changed() {
                        self.clear_password();
                    }
                    if self.focus_host {
                        host.request_focus();
                        self.focus_host = false;
                    }
                    if field(ui, "User", &mut self.draft.username, "").changed() {
                        self.clear_password();
                    }
                    ui.label("Password");
                    let password =
                        password_field(ui, &mut self.password, self.draft.remember_password);
                    if password.changed() {
                        self.credential_revision = self.credential_revision.wrapping_add(1);
                        self.password_updated = Instant::now();
                        self.pending_reconnect = false;
                    }
                    if self.focus_password {
                        password.request_focus();
                        self.focus_password = false;
                    }
                    connect_enter = password.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    ui.end_row();
                    ui.label("");
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut self.draft.remember_password, "Remember password")
                            .on_hover_text("Stored in OS keyring; never in contact files");
                        if self.loading_password.is_some() || self.saving_password {
                            ui.spinner();
                        }
                    });
                    ui.end_row();
                    field(ui, "Name", &mut self.draft.name, "Optional");
                });
            ui.horizontal(|ui| {
                ui.add_space(88.0);
                if ui
                    .add(
                        egui::Button::image_and_text(Icon::Settings.image(), "Options")
                            .image_tint_follows_text_color(true)
                            .frame(false)
                            .selected(self.options_open),
                    )
                    .clicked()
                {
                    self.options_open = !self.options_open;
                }
            });
            if self.options_open {
                egui::Grid::new("connection_options")
                    .num_columns(2)
                    .min_col_width(76.0)
                    .spacing(egui::vec2(12.0, 10.0))
                    .show(ui, |ui| {
                        if field(ui, "Domain", &mut self.draft.domain, "Optional").changed() {
                            self.clear_password();
                        }
                        ui.label("Security");
                        egui::ComboBox::from_id_salt("security")
                            .selected_text(self.draft.security.label())
                            .width(field_width)
                            .show_ui(ui, |ui| {
                                for security in [Security::Negotiate, Security::Nla, Security::Tls]
                                {
                                    ui.selectable_value(
                                        &mut self.draft.security,
                                        security,
                                        security.label(),
                                    );
                                }
                            });
                        ui.end_row();
                        ui.label("Size");
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut self.draft.width).range(640..=3840));
                            ui.label("×");
                            ui.add(egui::DragValue::new(&mut self.draft.height).range(480..=2160));
                        })
                        .response
                        .on_hover_text("Desktop size on next connection");
                        ui.end_row();
                        ui.label("Display");
                        display_mode_controls(ui, &mut self.draft.display_mode);
                        ui.end_row();
                        ui.label("Preset");
                        resolution_presets(ui, &mut self.draft.width, &mut self.draft.height);
                        ui.end_row();
                        ui.label("Remote scale");
                        egui::ComboBox::from_id_salt("remote_scale").selected_text(format!("{}%",self.draft.remote_scale)).show_ui(ui,|ui| {for value in [100,150,200] {ui.selectable_value(&mut self.draft.remote_scale,value,format!("{value}%"));}});
                        ui.end_row();
                        ui.label("Keyboard");
                        egui::ComboBox::from_id_salt("keyboard_layout").selected_text(self.draft.keyboard_layout.label()).show_ui(ui,|ui| {for layout in KeyboardLayout::ALL {ui.selectable_value(&mut self.draft.keyboard_layout,layout,layout.label());}});
                        ui.end_row();
                        ui.label("");ui.checkbox(&mut self.draft.auto_reconnect,"Reconnect after network loss");ui.end_row();
                        ui.label("");ui.checkbox(&mut self.draft.share_clipboard,"Share text clipboard").on_hover_text("Send local clipboard on paste. Remote copies update local clipboard while keyboard is captured. Text only; up to 256 KiB.");ui.end_row();
                    });
                ui.add_space(4.0);
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let connect = ui
                .add_enabled(
                    self.loading_password.is_none() && !self.saving_password,
                    egui::Button::image_and_text(Icon::Play.image(), "Connect")
                        .image_tint_follows_text_color(true)
                        .fill(ACCENT),
                )
                .clicked();
            if connect || connect_enter {
                self.run_command(Command::Connect, ui.ctx());
            }
            if ui
                .add_enabled(
                    self.storage_error.is_none()
                        && self.loading_password.is_none()
                        && !self.saving_password,
                    egui::Button::new("Save"),
                )
                .clicked()
            {
                self.save_profile();
            }
            if saved && ui.add(egui::Button::new("Delete").frame(false)).clicked() {
                self.delete_id = Some(self.draft.id);
            }
        });
    }

    fn remember_display(&mut self) {
        if let Some(active) = self.remote.active_profile.as_mut() {
            active.width = self.draft.width;
            active.height = self.draft.height;
            active.display_mode = self.draft.display_mode;
            active.zoom_percent = self.draft.zoom_percent;
        }
        if let Some(profile) = self
            .settings
            .connections
            .iter_mut()
            .find(|profile| profile.id == self.draft.id)
        {
            profile.width = self.draft.width;
            profile.height = self.draft.height;
            profile.display_mode = self.draft.display_mode;
            profile.zoom_percent = self.draft.zoom_percent;
            if let Err(error) = self.persist() {
                self.notice = Some(format!("{error:#}"));
            }
        }
    }

    fn request_resize(&mut self, size: [u16; 2]) {
        let size = normalized_size(size[0], size[1]);
        self.draft.width = size[0];
        self.draft.height = size[1];
        self.remote.last_resize = Some(size);
        if let Some(session) = &self.remote.session
            && let Err(error) = session.resize(size[0], size[1])
        {
            self.notice = Some(error.to_string());
        }
    }

    fn reconnect(&mut self) {
        self.remember_display();
        self.disconnect();
        self.focus_password = true;
        if self.draft.remember_password {
            self.load_password();
            self.pending_reconnect = self.loading_password.is_some();
        } else {
            self.notice = Some("Enter password to reconnect at selected resolution.".into());
        }
    }

    fn display_controls(&mut self, ui: &mut egui::Ui) {
        let previous = (self.draft.display_mode, self.draft.zoom_percent);
        display_mode_controls(ui, &mut self.draft.display_mode);
        if self.draft.display_mode == DisplayMode::Actual {
            ui.add(egui::Slider::new(&mut self.draft.zoom_percent, 50..=200).suffix("%"));
        }
        ui.separator();
        ui.label("Remote resolution");
        resolution_presets(ui, &mut self.draft.width, &mut self.draft.height);
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut self.draft.width).range(640..=3840));
            ui.label("×");
            ui.add(egui::DragValue::new(&mut self.draft.height).range(480..=2160));
        });
        let size = normalized_size(self.draft.width, self.draft.height);
        if ui
            .add_enabled(
                self.remote.connected && self.remote.resize_ready,
                egui::Button::new("Apply resolution"),
            )
            .clicked()
        {
            self.draft.display_mode = DisplayMode::Fit;
            self.request_resize(size);
            self.remember_display();
            ui.close();
        }
        if !self.remote.resize_ready {
            ui.label(
                RichText::new("Live resize unavailable")
                    .small()
                    .color(MUTED),
            );
            if ui.button("Reconnect at this resolution").clicked() {
                self.reconnect();
                ui.close();
            }
        }
        if previous != (self.draft.display_mode, self.draft.zoom_percent) {
            self.remote.last_resize = None;
            self.remote.resize_candidate = None;
            self.remember_display();
        }
    }

    fn desktop(&mut self, ui: &mut egui::Ui) {
        let Some(texture) = self.remote.texture.clone() else {
            ui.centered_and_justified(|ui| {
                ui.spinner();
            });
            return;
        };
        if self.keys.enter_remote == Some(self.draft.id)
            && self.remote.connected
            && !self.modal_open()
            && !self.drawer_open()
            && !self.keys.inhibit_remote
            && self.keys.leader.prefix.is_none()
            && ui.input(|input| {
                input.focused
                    && self.keys.held.is_empty()
                    && input.modifiers == egui::Modifiers::NONE
                    && !input.pointer.any_pressed()
            })
        {
            self.remote.capture = true;
            self.keys.insert_mode = false;
            self.keys.enter_remote = None;
            ui.ctx().request_repaint();
        }
        let available = ui.available_size();
        if self.draft.display_mode == DisplayMode::Resize
            && self.remote.connected
            && self.remote.resize_ready
        {
            let size = normalized_size(
                (available.x * ui.ctx().pixels_per_point()) as u16,
                (available.y * ui.ctx().pixels_per_point()) as u16,
            );
            if self.remote.last_resize != Some(size) {
                match self.remote.resize_candidate {
                    Some((candidate, since))
                        if candidate == size && since.elapsed() >= Duration::from_millis(400) =>
                    {
                        self.request_resize(size);
                        self.remote.resize_candidate = None;
                    }
                    Some((candidate, _)) if candidate == size => {}
                    _ => self.remote.resize_candidate = Some((size, Instant::now())),
                }
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
        }
        let native = egui::vec2(
            f32::from(self.remote.desktop_size[0]),
            f32::from(self.remote.desktop_size[1]),
        ) / ui.ctx().pixels_per_point();
        let actual = self.draft.display_mode == DisplayMode::Actual;
        let size = if actual {
            native * f32::from(self.draft.zoom_percent.clamp(50, 200)) / 100.0
        } else {
            native
                * (available.x / native.x)
                    .min(available.y / native.y)
                    .max(0.01)
        };
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .scroll_source(egui::scroll_area::ScrollSource {
                scroll_bar: true,
                drag: false,
                mouse_wheel: actual && !self.remote.capture,
            })
            .show(ui, |ui| {
                let rect = if actual {
                    ui.allocate_exact_size(size, egui::Sense::hover()).0
                } else {
                    let area = ui.allocate_exact_size(available, egui::Sense::hover()).0;
                    egui::Rect::from_center_size(area.center(), size)
                };
                let response = ui.put(
                    rect,
                    egui::Image::new((texture.id(), size)).sense(egui::Sense::click_and_drag()),
                );
                let visible = rect.intersect(ui.clip_rect());
                let clicked_elsewhere = ui.input(|input| {
                    input.pointer.any_pressed()
                        && input
                            .pointer
                            .interact_pos()
                            .is_some_and(|position| !visible.contains(position))
                });
                if self.remote.capture
                    && !clicked_elsewhere
                    && !self.modal_open()
                    && !self.drawer_open()
                    && !egui::Popup::is_any_open(ui.ctx())
                {
                    response.request_focus();
                    ui.memory_mut(|memory| {
                        memory.set_focus_lock_filter(
                            response.id,
                            egui::EventFilter {
                                tab: true,
                                horizontal_arrows: true,
                                vertical_arrows: true,
                                escape: true,
                            },
                        )
                    });
                }
                if self.remote.connected
                    && !self.modal_open()
                    && !self.drawer_open()
                    && !self.keys.inhibit_remote
                    && self.keys.leader.prefix.is_none()
                    && (response.clicked()
                        || response.drag_started()
                        || ui.input(|input| {
                            input.pointer.any_pressed()
                                && input
                                    .pointer
                                    .interact_pos()
                                    .is_some_and(|pos| visible.contains(pos))
                        }))
                {
                    response.request_focus();
                    self.remote.capture = true;
                    self.keys.insert_mode = false;
                    ui.ctx().request_repaint();
                }
                if ui.input(|input| input.key_pressed(egui::Key::F8)) {
                    response.surrender_focus();
                    self.remote.capture = false;
                }
                if self.modal_open()
                    || self.drawer_open()
                    || self.keys.leader.prefix.is_some()
                    || self.keys.inhibit_remote
                    || !self.remote.connected
                    || !ui.input(|input| input.focused)
                    || !response.has_focus()
                {
                    self.remote.capture = false;
                }
                let captured = self.keys.remote_input.take().filter(|input| {
                    self.remote
                        .active_profile
                        .as_ref()
                        .is_some_and(|profile| profile.id == input.id)
                });
                let events = if self.remote.capture {
                    let (source, modifiers) = captured
                        .map(|input| (input.events, input.modifiers))
                        .unwrap_or_else(|| {
                            ui.input(|input| {
                                (
                                    input
                                        .events
                                        .iter()
                                        .filter(|event| !keyboard::keyboard_event(event))
                                        .cloned()
                                        .collect(),
                                    input.modifiers,
                                )
                            })
                        });
                    let share = self
                        .remote
                        .active_profile
                        .as_ref()
                        .is_some_and(|profile| profile.share_clipboard);
                    if let Some(session) = &self.remote.session {
                        session.clipboard_focus(true);
                    }
                    let has_paste = share
                        && source
                            .iter()
                            .any(|event| matches!(event, egui::Event::Paste(_)));
                    let events: Vec<_> = source
                        .iter()
                        .filter(|event| {
                            !has_paste
                                || !matches!(
                                    event,
                                    egui::Event::Paste(_)
                                        | egui::Event::Key {
                                            key: egui::Key::V,
                                            ..
                                        }
                                )
                        })
                        .cloned()
                        .collect();
                    if has_paste && let Some(session) = &self.remote.session {
                        for event in &source {
                            if let egui::Event::Paste(text) = event
                                && let Err(error) = session.paste(text.clone())
                            {
                                self.notice = Some(error.to_string());
                            }
                        }
                    }
                    self.remote
                        .input
                        .translate(&events, modifiers, rect, self.remote.desktop_size)
                } else {
                    if let Some(session) = &self.remote.session {
                        session.clipboard_focus(false);
                    }
                    self.remote.input.release()
                };
                self.send(events);
                if self.remote.capture
                    && self.remote.connected
                    && let Some(position) = ui
                        .input(|input| input.pointer.hover_pos())
                        .filter(|pos| visible.contains(*pos))
                {
                    match &self.remote.cursor {
                        RemoteCursor::Default => {}
                        RemoteCursor::Hidden => ui.ctx().set_cursor_icon(egui::CursorIcon::None),
                        RemoteCursor::Bitmap(pointer) => {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
                            if let Some(texture) = &self.remote.cursor_texture {
                                let scale = egui::vec2(
                                    rect.width() / f32::from(self.remote.desktop_size[0]),
                                    rect.height() / f32::from(self.remote.desktop_size[1]),
                                );
                                let origin = position
                                    - egui::vec2(
                                        f32::from(pointer.hotspot_x) * scale.x,
                                        f32::from(pointer.hotspot_y) * scale.y,
                                    );
                                let cursor_rect = egui::Rect::from_min_size(
                                    origin,
                                    egui::vec2(
                                        f32::from(pointer.width) * scale.x,
                                        f32::from(pointer.height) * scale.y,
                                    ),
                                );
                                ui.painter().with_clip_rect(visible).image(
                                    texture.id(),
                                    cursor_rect,
                                    egui::Rect::from_min_max(
                                        egui::Pos2::ZERO,
                                        egui::pos2(1.0, 1.0),
                                    ),
                                    Color32::WHITE,
                                );
                            }
                        }
                    }
                }
            });
    }

    fn certificate_dialog(&mut self, ctx: &egui::Context) {
        if self.remote.certificate.is_none() {
            return;
        }
        let mut decision = None;
        egui::Modal::new(egui::Id::new("certificate")).show(ctx, |ui| {
            ui.set_width(480.0);
            let cert = self
                .remote
                .certificate
                .as_ref()
                .expect("certificate is present");
            ui.label(format!("Verify {}", cert.endpoint));
            ui.label("Compare this SHA-256 fingerprint with the server:");
            ui.add(
                egui::Label::new(RichText::new(&cert.fingerprint).monospace())
                    .wrap()
                    .selectable(true),
            );
            if let Some(previous) = &cert.previous {
                ui.colored_label(
                    Color32::from_rgb(255, 191, 120),
                    "Certificate changed since last trusted.",
                );
                ui.label(
                    RichText::new(format!("Previous: {previous}"))
                        .monospace()
                        .size(11.0),
                );
            }
            ui.collapsing("Details", |ui| {
                ui.label(&cert.reason);
            });
            ui.add_enabled_ui(self.storage_error.is_none(), |ui| {
                ui.checkbox(
                    &mut self.remote.remember_certificate,
                    "Remember for this server",
                );
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    decision = Some(false);
                }
                if ui.button("Trust and connect").clicked() {
                    decision = Some(true);
                }
            });
        });
        if let Some(accepted) = decision
            && let Some(cert) = self.remote.certificate.take()
        {
            if accepted && self.remote.remember_certificate {
                let previous = self
                    .settings
                    .certificates
                    .insert(cert.endpoint.clone(), cert.fingerprint);
                if let Err(error) = self.persist() {
                    if let Some(previous) = previous {
                        self.settings.certificates.insert(cert.endpoint, previous);
                    } else {
                        self.settings.certificates.remove(&cert.endpoint);
                    }
                    self.notice = Some(format!("Could not remember certificate: {error:#}"));
                    let _ = cert.reply.send(false);
                    return;
                }
            }
            let _ = cert.reply.send(accepted);
            if !accepted {
                self.disconnect();
            }
        }
    }

    fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(id) = self.delete_id else {
            return;
        };
        egui::Modal::new(egui::Id::new("delete")).show(ctx, |ui| {
            let name = self
                .settings
                .connections
                .iter()
                .find(|profile| profile.id == id)
                .map(|profile| profile.title())
                .unwrap_or("connection");
            ui.label(format!("Delete {name}?"));
            ui.horizontal(|ui| {
                let pending = self.pending_delete.is_some();
                if ui
                    .add_enabled(!pending, egui::Button::new("Cancel"))
                    .clicked()
                {
                    self.delete_id = None;
                }
                if ui
                    .add_enabled(!pending, egui::Button::new("Delete"))
                    .clicked()
                    && let Some(profile) = self
                        .settings
                        .connections
                        .iter()
                        .find(|profile| profile.id == id)
                        .cloned()
                {
                    match self.credentials.forget(profile) {
                        Ok(()) => self.pending_delete = Some(id),
                        Err(error) => self.notice = Some(error),
                    }
                }
                if pending {
                    ui.spinner();
                }
            });
        });
    }
}

impl App {
    fn ui(&mut self, ctx: &egui::Context) {
        if self.modal_open() || self.drawer_open() {
            self.remote.release();
        }
        self.poll(ctx);
        if self.import_result.is_some() || self.export_result.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.keyboard_input(ctx);
        if self.drawer_open()
            && !self.modal_open()
            && self.drawer_rect.is_some_and(|rect| {
                ctx.input(|input| {
                    input.pointer.any_pressed()
                        && input.pointer.interact_pos().is_some_and(|position| {
                            position.y >= rect.top() && position.x < rect.left() - 4.0
                        })
                })
            })
        {
            self.close_drawer(ctx);
            ctx.input_mut(|input| {
                input
                    .events
                    .retain(|event| !keyboard::keyboard_event(event))
            });
        }
        if self.import_result.is_none() {
            let paths: Vec<_> = ctx.input(|input| {
                input
                    .raw
                    .dropped_files
                    .iter()
                    .filter_map(|file| file.path.clone())
                    .filter(|path| {
                        path.extension()
                            .is_some_and(|ext| ext == "remmina" || ext == "json")
                    })
                    .collect()
            });
            if !paths.is_empty() {
                self.start_import(paths);
            }
        }
        self.expire_password(Instant::now(), ctx.input(|input| input.focused));
        if !self.password.is_empty() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        let transient_was_open = self.modal_open();
        self.sidebar(ctx);
        self.session_toolbar(ctx);
        if self.focus_host || self.focus_password {
            self.open_contact_drawer();
        }
        self.settings_drawer(ctx);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BACKGROUND)
                    .inner_margin(if self.remote.session.is_some() { 8 } else { 20 }),
            )
            .show(ctx, |ui| {
                if let Some(error) = &self.storage_error {
                    ui.label(error);
                    ui.label(
                        RichText::new("Saving disabled. Fix configuration and restart.")
                            .small()
                            .color(MUTED),
                    );
                    ui.add_space(8.0);
                }
                if let Some(message) = self.notice.clone().or_else(|| self.remote.notice.clone()) {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(&message);
                        let failure = self.failure.or_else(|| if self.notice.is_none() { self.remote.failure } else { None });
                        if let Some(failure) = failure {
                            ui.label(RichText::new(failure.hint()).small().color(MUTED));
                            if ui.small_button("Copy diagnostics").on_hover_text("Copies version, platform, failure code and display options. No server, account, password, fingerprint or raw error text.").clicked() {
                                let profile = self.remote.active_profile.as_ref().unwrap_or(&self.draft);
                                ctx.copy_text(crate::diagnostics::report(failure, profile, self.remote.desktop_size));
                            }
                        }
                        if Icon::Close.button(ui, "Dismiss").clicked() {
                            self.notice = None;
                            self.remote.notice = None;
                            self.remote.failure = None;
                            self.failure = None;
                        }
                    });
                    ui.add_space(8.0);
                }
                if self.remote.session.is_some() {
                    self.desktop(ui);
                } else {
                    self.connection_preview(ui);
                }
            });
        self.trust_dialog(ctx);
        self.certificate_dialog(ctx);
        self.delete_dialog(ctx);
        self.import_dialog(ctx);
        self.export_dialog(ctx);
        self.keyboard_ui(ctx);
        if transient_was_open && !self.modal_open() {
            self.restore_command_focus(ctx);
        }
        if self.fullscreen && self.remote.session.is_none() {
            self.fullscreen = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ui(ctx);
    }
}

fn field(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str) -> egui::Response {
    ui.label(label);
    let response = ui.add(
        egui::TextEdit::singleline(value)
            .id(egui::Id::new(("contact_field", label)))
            .hint_text(hint)
            .margin(egui::Margin::symmetric(8, 6))
            .desired_width(ui.spacing().text_edit_width),
    );
    ui.end_row();
    response
}

fn password_field(ui: &mut egui::Ui, password: &mut String, remember: bool) -> egui::Response {
    let id = egui::Id::new("connection_password");
    let clear_history = |ctx: &egui::Context| {
        if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
            state.clear_undoer();
            state.store(ctx, id);
        }
    };
    // The toolkit keeps plaintext undo snapshots even for password widgets.
    // Clear before handling shortcuts, and again after processing this frame.
    clear_history(ui.ctx());
    let response = ui.add(
        egui::TextEdit::singleline(password)
            .id(id)
            .password(true)
            .hint_text(if remember {
                "Enter or use saved password"
            } else {
                "Password"
            })
            .margin(egui::Margin::symmetric(8, 6))
            .desired_width(ui.spacing().text_edit_width),
    );
    clear_history(ui.ctx());
    response
}

fn display_mode_controls(ui: &mut egui::Ui, mode: &mut DisplayMode) {
    ui.vertical(|ui| {
        ui.selectable_value(mode, DisplayMode::Fit, "Fit to window");
        ui.selectable_value(mode, DisplayMode::Actual, "Actual size / zoom");
        ui.selectable_value(mode, DisplayMode::Resize, "Resize remote to window");
    });
}

fn resolution_presets(ui: &mut egui::Ui, width: &mut u16, height: &mut u16) {
    egui::ComboBox::from_id_salt("resolution_preset")
        .selected_text(format!("{width} × {height}"))
        .show_ui(ui, |ui| {
            for &[w, h] in RESOLUTIONS {
                if ui
                    .selectable_label(*width == w && *height == h, format!("{w} × {h}"))
                    .clicked()
                {
                    *width = w;
                    *height = h;
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_click_on_contact_requests_connection_without_exposing_credentials() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = App::load(
            &ctx,
            Ok(Store {
                path: directory.path().join("connections.json"),
            }),
        );
        let profile = Profile {
            address: "lab.example".into(),
            username: "alice".into(),
            remember_password: false,
            ..Profile::default()
        };
        app.draft = profile.clone();
        app.settings.connections.push(profile);
        for click in [false, true, true] {
            let position = egui::pos2(80.0, 68.0);
            let events = if click {
                vec![
                    egui::Event::PointerMoved(position),
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]
            } else {
                Vec::new()
            };
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 640.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.sidebar(ctx),
            );
        }
        assert_eq!(app.notice.as_deref(), Some("Enter a password."));
        assert!(app.remote.session.is_none());
    }

    #[test]
    fn enter_in_search_connects_after_text_edit_releases_focus() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = App::load(
            &ctx,
            Ok(Store {
                path: directory.path().join("connections.json"),
            }),
        );
        app.settings.connections.push(Profile {
            address: "lab.example".into(),
            username: "alice".into(),
            remember_password: false,
            ..Profile::default()
        });
        app.search = "lab".into();
        app.focus_search = true;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(960.0, 640.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(raw.clone(), |ctx| app.sidebar(ctx));
        let mut enter = raw;
        enter.events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        let _ = ctx.run(enter, |ctx| app.sidebar(ctx));
        assert_eq!(app.notice.as_deref(), Some("Enter a password."));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn switching_preserves_sessions_releases_keys_and_closes_only_selected() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        struct NoVault;
        impl crate::credentials::Vault for NoVault {
            fn load(&self, _: &Profile) -> Result<Option<Zeroizing<String>>, String> {
                Ok(None)
            }
            fn save(&self, _: &Profile, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn forget(&self, _: &Profile) -> Result<(), String> {
                Ok(())
            }
        }
        async fn wait(app: &mut App, ctx: &egui::Context, check: impl Fn(&App) -> bool) {
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    app.poll(ctx);
                    if check(app) {
                        break;
                    }
                    if let Some(error) = &app.remote.notice {
                        panic!("session failed: {error}");
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
        }
        tokio::task::LocalSet::new()
            .run_until(async {
                let ctx = egui::Context::default();
                let directory = tempfile::tempdir().unwrap();
                let mut app = App::load(
                    &ctx,
                    Ok(Store {
                        path: directory.path().join("connections.json"),
                    }),
                );
                app.credentials = CredentialWorker::with_vault(ctx.clone(), Box::new(NoVault));
                let mut profiles = Vec::new();
                let mut tasks = Vec::new();
                let counters: Vec<_> = (0..2).map(|_| Arc::new(AtomicUsize::new(0))).collect();
                for (index, counter) in counters.iter().enumerate() {
                    let (mut server, _identity, cert) =
                        crate::session::tests::server(index == 1, counter.clone());
                    let handle = server.handle().clone();
                    tasks.push(tokio::task::spawn_local(async move { server.run().await }));
                    let address = tokio::time::timeout(Duration::from_secs(3), handle.local_addr())
                        .await
                        .unwrap()
                        .unwrap()
                        .unwrap();
                    let profile = Profile {
                        address: address.to_string(),
                        username: "alice".into(),
                        width: 640,
                        height: 480,
                        remember_password: false,
                        share_clipboard: true,
                        security: if index == 1 {
                            Security::Nla
                        } else {
                            Security::Tls
                        },
                        ..Profile::default()
                    };
                    app.settings.certificates.insert(
                        profile.validate().unwrap().key(),
                        crate::tls::fingerprint(&cert),
                    );
                    app.select_contact(profile.clone());
                    app.password = Zeroizing::new("test-password".into());
                    app.connect(&ctx);
                    wait(&mut app, &ctx, |app| {
                        app.remote.connected && app.remote.texture.is_some() && !app.saving_password
                    })
                    .await;
                    profiles.push(profile);
                }
                assert_eq!(app.background.len(), 1);
                for profile in &profiles {
                    let endpoint = profile.validate().unwrap().key();
                    assert!(app.endpoint_in_use(&endpoint));
                    assert!(app.forget_trust(&endpoint).is_err());
                    assert!(app.settings.certificates.contains_key(&endpoint));
                }
                let first_frame = app.background[0].session.as_ref().unwrap().frame.clone();
                app.select_contact(profiles[0].clone());
                assert!(Arc::ptr_eq(
                    &first_frame,
                    &app.remote.session.as_ref().unwrap().frame
                ));
                app.remote.capture = true;
                app.remote.session.as_ref().unwrap().clipboard_focus(true);
                let keys = app.remote.input.translate(
                    &[],
                    egui::Modifiers::CTRL,
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 480.0)),
                    [640, 480],
                );
                app.send(keys);
                wait(&mut app, &ctx, |_| counters[0].load(Ordering::Relaxed) >= 1).await;
                app.select_contact(profiles[1].clone());
                wait(&mut app, &ctx, |_| counters[0].load(Ordering::Relaxed) >= 2).await;
                assert!(!app.remote.capture);
                assert!(!app.background[0].capture);
                assert_eq!(
                    counters[1].load(Ordering::Relaxed),
                    0,
                    "keys crossed sessions"
                );
                assert!(app.background[0].input.release().is_empty());
                app.disconnect();
                assert_eq!(app.background.len(), 1);
                app.select_contact(profiles[0].clone());
                assert!(app.remote.connected);
                assert!(Arc::ptr_eq(
                    &first_frame,
                    &app.remote.session.as_ref().unwrap().frame
                ));
                assert!(app.background.is_empty());
                app.disconnect();
                for task in tasks {
                    task.abort();
                    let _ = task.await;
                }
            })
            .await;
    }

    #[test]
    fn session_view_limit_also_bounds_retained_failures() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = App::load(
            &ctx,
            Ok(Store {
                path: dir.path().join("connections.json"),
            }),
        );
        for _ in 0..MAX_SESSIONS {
            app.background.push(Desktop {
                active_profile: Some(Profile::default()),
                notice: Some("Session ended".into()),
                ..Desktop::default()
            });
        }
        app.connect(&ctx);
        assert!(app.notice.as_ref().unwrap().contains("limit 8"));
        assert!(app.remote.session.is_none());
    }

    #[test]
    fn password_undo_cannot_restore_a_cleared_secret() {
        use egui::text::{CCursor, CCursorRange};
        let ctx = egui::Context::default();
        let id = egui::Id::new("connection_password");
        let cursor = CCursorRange::one(CCursor::new(0));
        let empty = (cursor, String::new());
        let mut state = egui::text_edit::TextEditState::default();
        let mut history = state.undoer();
        history.feed_state(0.0, &(cursor, "old-secret".into()));
        history.feed_state(2.0, &(cursor, "old-secret".into()));
        history.feed_state(4.0, &empty);
        assert!(history.has_undo(&empty));
        state.set_undoer(history);
        state.store(&ctx, id);
        ctx.memory_mut(|memory| memory.request_focus(id));
        let modifiers = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        let mut password = String::new();
        let _ = ctx.run(
            egui::RawInput {
                focused: true,
                modifiers,
                events: vec![egui::Event::Key {
                    key: egui::Key::Z,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    password_field(ui, &mut password, true);
                });
            },
        );
        assert!(password.is_empty());
        assert!(
            !egui::TextEdit::load_state(&ctx, id)
                .unwrap()
                .undoer()
                .has_undo(&empty)
        );
    }

    #[test]
    fn timeout_and_focus_loss_wipe_password_and_cancel_late_reloads() {
        for focused in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let ctx = egui::Context::default();
            let mut app = App::load(
                &ctx,
                Ok(Store {
                    path: dir.path().join("connections.json"),
                }),
            );
            app.password = Zeroizing::new("private-fixture".into());
            let token = (app.draft.id, app.credential_revision);
            app.loading_password = Some(token);
            app.pending_reconnect = true;
            let now = if focused {
                app.password_updated + Duration::from_secs(61)
            } else {
                app.password_updated
            };
            app.expire_password(now, focused);
            assert!(app.password.is_empty());
            assert!(app.loading_password.is_none());
            assert!(!app.pending_reconnect);
            let (sender, receiver) = std::sync::mpsc::channel();
            app.credentials.replies = receiver;
            sender
                .send(CredentialReply::Loaded {
                    id: token.0,
                    revision: token.1,
                    result: Ok(Some(Zeroizing::new("stale-fixture".into()))),
                })
                .unwrap();
            app.poll(&ctx);
            assert!(app.password.is_empty());
            assert!(app.remote.session.is_none());
        }
    }

    #[test]
    fn empty_password_loads_vault_and_never_silently_attempts_blank_sign_in() {
        struct Missing;
        impl crate::credentials::Vault for Missing {
            fn load(&self, _: &Profile) -> Result<Option<Zeroizing<String>>, String> {
                Ok(None)
            }
            fn save(&self, _: &Profile, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn forget(&self, _: &Profile) -> Result<(), String> {
                Ok(())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = App::load(
            &ctx,
            Ok(Store {
                path: dir.path().join("connections.json"),
            }),
        );
        app.credentials = CredentialWorker::with_vault(ctx.clone(), Box::new(Missing));
        app.draft.address = "127.0.0.1:9".into();
        app.draft.username = "fixture".into();
        app.connect(&ctx);
        assert!(app.remote.session.is_none());
        assert!(app.loading_password.is_some());
        assert!(app.pending_reconnect);
        let reply = app
            .credentials
            .replies
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        app.credentials.replies = receiver;
        sender.send(reply).unwrap();
        app.poll(&ctx);
        assert!(app.remote.session.is_none());
        assert!(!app.pending_reconnect);
        assert!(app.notice.as_ref().unwrap().contains("No saved password"));
    }

    #[test]
    fn successful_password_save_removes_the_ui_copy() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = App::load(
            &ctx,
            Ok(Store {
                path: dir.path().join("connections.json"),
            }),
        );
        app.password = Zeroizing::new("fixture-secret".into());
        app.saving_password = true;
        let (sender, receiver) = std::sync::mpsc::channel();
        app.credentials.replies = receiver;
        sender
            .send(CredentialReply::Saved {
                id: app.draft.id,
                result: Ok(()),
            })
            .unwrap();
        app.poll(&ctx);
        assert!(app.password.is_empty());
        assert!(!app.saving_password);
        assert!(app.draft.remember_password);
    }

    #[test]
    fn late_keyring_load_cannot_replace_typed_password() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::load(
            &egui::Context::default(),
            Ok(Store {
                path: dir.path().join("connections.json"),
            }),
        );
        let id = app.draft.id;
        app.loading_password = Some((id, 1));
        app.pending_reconnect = true;
        app.credential_revision = 2;
        app.password = Zeroizing::new("newly-typed".into());
        let (sender, receiver) = std::sync::mpsc::channel();
        app.credentials.replies = receiver;
        sender
            .send(CredentialReply::Loaded {
                id,
                revision: 1,
                result: Ok(Some(Zeroizing::new("old-stored".into()))),
            })
            .unwrap();
        app.poll(&egui::Context::default());
        assert_eq!(app.password.as_str(), "newly-typed");
        assert!(app.loading_password.is_none());
        assert!(!app.pending_reconnect);
    }

    #[test]
    fn invalid_configuration_disables_writes_even_after_editing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connections.json");
        std::fs::write(&path, "broken").unwrap();
        let mut app = App::load(&egui::Context::default(), Ok(Store { path: path.clone() }));
        app.draft.address = "server".into();
        app.draft.username = "alice".into();
        app.save_profile();
        assert!(app.settings.connections.is_empty());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "broken");
    }
}
