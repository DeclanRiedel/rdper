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
    icons::Icon,
    input::Input,
    session::{CertificateChallenge, Event, RemoteCursor, Session},
};

const MUTED: Color32 = Color32::from_gray(150);
const BACKGROUND: Color32 = Color32::from_rgb(18, 25, 27);
const SIDEBAR: Color32 = Color32::from_rgb(16, 27, 29);
const ACCENT: Color32 = Color32::from_rgb(0, 73, 83);
const ACCENT_LIGHT: Color32 = Color32::from_rgb(105, 177, 178);

pub struct App {
    settings: Settings,
    store: Option<Store>,
    storage_error: Option<String>,
    draft: Profile,
    password: Zeroizing<String>,
    search: String,
    session: Option<Session>,
    session_title: String,
    connected: bool,
    status: String,
    notice: Option<String>,
    certificate: Option<CertificateChallenge>,
    remember_certificate: bool,
    delete_id: Option<Uuid>,
    texture: Option<egui::TextureHandle>,
    desktop_size: [u16; 2],
    input: Input,
    capture: bool,
    fullscreen: bool,
    options_open: bool,
    focus_host: bool,
    focus_password: bool,
    credentials: CredentialWorker,
    credential_revision: u64,
    loading_password: Option<(Uuid, u64)>,
    saving_password: bool,
    pending_delete: Option<Uuid>,
    active_profile: Option<Profile>,
    sidebar_visible: bool,
    reveal_active: bool,
    resize_ready: bool,
    resize_candidate: Option<([u16; 2], Instant)>,
    last_resize: Option<[u16; 2]>,
    pending_reconnect: bool,
    password_updated: Instant,
    focus_search: bool,
    import_path: Option<String>,
    import_result: Option<std::sync::mpsc::Receiver<Result<Vec<Profile>, String>>>,
    cursor: RemoteCursor,
    cursor_texture: Option<egui::TextureHandle>,
    last_contact_click: Option<(Uuid, Instant)>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self::load(&cc.egui_ctx, Store::new())
    }

    fn load(ctx: &egui::Context, store: Result<Store>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = BACKGROUND;
        visuals.window_fill = Color32::from_rgb(24, 37, 40);
        visuals.extreme_bg_color = Color32::from_rgb(27, 38, 41);
        visuals.selection.bg_fill = ACCENT;
        visuals.selection.stroke.color = ACCENT_LIGHT;
        visuals.hyperlink_color = ACCENT_LIGHT;
        visuals.widgets.active.bg_fill = ACCENT;
        visuals.widgets.active.fg_stroke.color = Color32::WHITE;
        visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;
        visuals.widgets.noninteractive.bg_stroke =
            egui::Stroke::new(1.0_f32, Color32::from_gray(48));
        ctx.set_visuals(visuals);
        egui_extras::install_image_loaders(ctx);
        ctx.style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 8.0);
            style.spacing.button_padding = egui::vec2(10.0, 6.0);
            style.spacing.interact_size.y = 28.0;
        });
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
        Self {
            settings,
            store,
            storage_error,
            draft: Profile::default(),
            password: Zeroizing::new(String::new()),
            search: String::new(),
            session: None,
            session_title: String::new(),
            connected: false,
            status: "Ready to connect".into(),
            notice: None,
            certificate: None,
            remember_certificate: false,
            delete_id: None,
            texture: None,
            desktop_size: [1600, 900],
            input: Input::default(),
            capture: false,
            fullscreen: false,
            options_open: false,
            focus_host: true,
            focus_password: false,
            credentials: CredentialWorker::new(ctx.clone()),
            credential_revision: 0,
            loading_password: None,
            saving_password: false,
            pending_delete: None,
            active_profile: None,
            sidebar_visible: true,
            reveal_active: false,
            resize_ready: false,
            resize_candidate: None,
            last_resize: None,
            pending_reconnect: false,
            password_updated: Instant::now(),
            focus_search: false,
            import_path: None,
            import_result: None,
            cursor: RemoteCursor::Default,
            cursor_texture: None,
            last_contact_click: None,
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
        self.clear_password();
        if self.draft.remember_password {
            let token = (self.draft.id, self.credential_revision);
            match self.credentials.load(self.draft.clone(), token.1) {
                Ok(()) => self.loading_password = Some(token),
                Err(error) => self.notice = Some(error),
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
                match self.credentials.save(
                    self.draft.clone(),
                    previous_profile,
                    self.password.clone(),
                ) {
                    Ok(()) => self.saving_password = true,
                    Err(error) => self.notice = Some(error),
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
        if self.loading_password.is_some() || self.saving_password {
            return;
        }
        if self.draft.display_mode == DisplayMode::Resize {
            let area = ctx.content_rect().size()
                - egui::vec2(if self.sidebar_visible { 236.0 } else { 16.0 }, 54.0);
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
                self.session = Some(session);
                self.session_title = self.draft.title().to_owned();
                self.active_profile = Some(self.draft.clone());
                self.reveal_active = true;
                self.resize_ready = false;
                self.resize_candidate = None;
                self.last_resize = None;
                self.status = "Connecting…".into();
                self.notice = None;
                self.texture = None;
                self.connected = false;
                self.capture = false;
                self.input = Input::default();
            }
            Err(error) => self.notice = Some(format!("{error:#}")),
        }
    }

    fn disconnect(&mut self) {
        self.certificate = None;
        self.session = None;
        self.connected = false;
        self.capture = false;
        self.texture = None;
        self.input = Input::default();
        self.status = "Disconnected".into();
        self.active_profile = None;
        self.resize_ready = false;
        self.resize_candidate = None;
        self.last_resize = None;
        self.cursor = RemoteCursor::Default;
        self.cursor_texture = None;
        self.last_contact_click = None;
    }

    fn send(&mut self, events: Vec<ironrdp::pdu::input::fast_path::FastPathInputEvent>) {
        if let Some(session) = &self.session
            && let Err(error) = session.send(events)
        {
            self.notice = Some(format!("{error:#}"));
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
                            && self.session.is_none()
                        {
                            match result {
                                Ok(Some(password)) => {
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
                                    if reconnect {
                                        self.notice = Some(
                                            "No saved password. Enter a password to connect."
                                                .into(),
                                        );
                                    }
                                }
                                Err(error) => {
                                    self.notice = Some(error);
                                }
                            }
                        }
                    }
                }
                CredentialReply::Saved { id, result } => {
                    self.saving_password = false;
                    if let Err(error) = result {
                        self.notice = Some(format!("Contact saved; {error}"));
                    } else if self.draft.id == id && self.session.is_none() {
                        if self.draft.remember_password {
                            self.clear_password();
                        }
                        self.notice = None;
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
        let mut events = Vec::new();
        if let Some(session) = &self.session {
            for _ in 0..64 {
                match session.events.try_recv() {
                    Ok(event) => events.push(event),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        if !events.iter().any(|event| matches!(event, Event::Closed(_))) {
                            events.push(Event::Closed("Session ended.".into()));
                        }
                        break;
                    }
                }
            }
        }
        if events.len() == 64 {
            ctx.request_repaint();
        }
        for event in events {
            match event {
                Event::Status(status) => self.status = status.into(),
                Event::Connected => {
                    self.connected = true;
                    self.status = "Connected".into();
                }
                Event::Reconnecting { attempt, delay } => {
                    self.connected = false;
                    self.capture = false;
                    self.input = Input::default();
                    self.resize_ready = false;
                    self.last_resize = None;
                    self.status = format!("Reconnecting {attempt}/3 in {delay}s…");
                }
                Event::Clipboard(text) => {
                    if self.capture
                        && ctx.input(|input| input.focused)
                        && self
                            .active_profile
                            .as_ref()
                            .is_some_and(|p| p.share_clipboard)
                    {
                        ctx.copy_text(text.to_string());
                    }
                }
                Event::Notice(message) => self.notice = Some(message.into()),
                Event::ResizeReady(ready) => self.resize_ready = ready,
                Event::ResizeFailed(reason) => {
                    self.resize_ready = false;
                    self.notice = Some(reason.into());
                }
                Event::Certificate(challenge) => {
                    self.certificate = Some(challenge);
                    self.remember_certificate = false;
                }
                Event::Closed(reason) => {
                    self.disconnect();
                    self.notice = Some(reason);
                }
            }
        }
        if let Some(cursor) = self
            .session
            .as_ref()
            .and_then(|session| session.cursor.lock().ok()?.take())
        {
            self.cursor_texture = if let RemoteCursor::Bitmap(pointer) = &cursor {
                if pointer.width > 0 && pointer.height > 0 {
                    Some(ctx.load_texture(
                        "remote-cursor",
                        egui::ColorImage::from_rgba_unmultiplied(
                            [usize::from(pointer.width), usize::from(pointer.height)],
                            &pointer.bitmap_data,
                        ),
                        egui::TextureOptions::NEAREST,
                    ))
                } else {
                    None
                }
            } else {
                None
            };
            self.cursor = cursor;
        }
        let frame = self
            .session
            .as_ref()
            .and_then(|session| session.frame.lock().ok()?.take());
        if let Some(frame) = frame {
            let resized = self.desktop_size != [frame.width, frame.height];
            self.desktop_size = [frame.width, frame.height];
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [frame.region.width, frame.region.height],
                &frame.rgba,
            );
            let options = if self.draft.display_mode == DisplayMode::Actual {
                egui::TextureOptions::NEAREST
            } else {
                egui::TextureOptions::LINEAR
            };
            if let Some(texture) = self.texture.as_mut() {
                if resized {
                    texture.set(image, options);
                } else {
                    texture.set_partial([frame.region.x, frame.region.y], image, options);
                }
            } else {
                self.texture = Some(ctx.load_texture("remote-desktop", image, options));
            }
        }
    }

    fn select_contact(&mut self, profile: Profile) {
        self.draft = profile;
        self.clear_password();
        self.notice = None;
        self.focus_host = false;
        self.focus_password = true;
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
                        profiles.extend(crate::import::read(&path)?);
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
            ui.label("Remmina file or folder");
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
            .exact_width(220.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(SIDEBAR).inner_margin(10))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add(Icon::Search.image().tint(MUTED));
                    let width = (ui.available_width() - 72.0).max(40.0);
                    let search = ui.add(
                        egui::TextEdit::singleline(&mut self.search)
                            .id_salt("contact_search")
                            .hint_text("Filter")
                            .frame(false)
                            .desired_width(width),
                    );
                    if self.focus_search {
                        search.request_focus();
                        self.focus_search = false;
                    }
                    if (search.has_focus()
                        || (search.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter))))
                        && self.session.is_none()
                    {
                        let matches: Vec<_> = self
                            .settings
                            .connections
                            .iter()
                            .filter(|profile| {
                                format!("{} {} {}", profile.name, profile.address, profile.username)
                                    .to_lowercase()
                                    .contains(&self.search.to_lowercase())
                            })
                            .cloned()
                            .collect();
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
                                    (Some(index), _) => (index + matches.len() - 1) % matches.len(),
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
                        .add_enabled_ui(self.session.is_none(), |ui| {
                            Icon::Add.button(ui, "New connection")
                        })
                        .inner
                        .clicked()
                    {
                        self.draft = Profile::default();
                        self.clear_password();
                        self.notice = None;
                        self.focus_host = true;
                        self.focus_password = false;
                    }
                    let menu = Icon::Settings.button(ui, "Contacts");
                    egui::Popup::menu(&menu).show(|ui| {
                        if ui
                            .add_enabled(
                                self.session.is_none() && self.import_result.is_none(),
                                egui::Button::new("Import Remmina…"),
                            )
                            .clicked()
                        {
                            self.import_path =
                                Some(crate::import::default_path().to_string_lossy().into_owned());
                            ui.close();
                        }
                    });
                });
                ui.add_space(4.0);
                let query = self.search.to_lowercase();
                let profiles: Vec<_> = self
                    .settings
                    .connections
                    .iter()
                    .filter(|profile| {
                        format!("{} {} {}", profile.name, profile.address, profile.username)
                            .to_lowercase()
                            .contains(&query)
                            || self
                                .active_profile
                                .as_ref()
                                .is_some_and(|active| active.id == profile.id)
                    })
                    .cloned()
                    .collect();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if profiles.is_empty() && !query.is_empty() {
                        ui.label(RichText::new("No matches").small().color(MUTED));
                    }
                    for profile in profiles {
                        let active = self
                            .active_profile
                            .as_ref()
                            .is_some_and(|active| active.id == profile.id);
                        let selected =
                            active || (self.session.is_none() && self.draft.id == profile.id);
                        let mut button = egui::Button::image_and_text(
                            Icon::Desktop.image(),
                            RichText::new(profile.title()).color(if active && self.connected {
                                Color32::WHITE
                            } else {
                                ui.visuals().text_color()
                            }),
                        )
                        .image_tint_follows_text_color(true)
                        .truncate()
                        .selected(selected)
                        .frame_when_inactive(selected)
                        .min_size(egui::vec2(ui.available_width(), 36.0));
                        if selected {
                            button = button.fill(if active && self.connected {
                                ACCENT
                            } else {
                                Color32::from_rgb(31, 44, 47)
                            });
                        }
                        let response = ui
                            .push_id(profile.id, |ui| {
                                ui.add_enabled(self.session.is_none() || active, button)
                            })
                            .inner
                            .on_hover_text(format!("{}@{}", profile.username, profile.address));
                        if active && self.reveal_active {
                            response.scroll_to_me(Some(egui::Align::Center));
                        }
                        if response.clicked() && self.session.is_none() {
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
                            if ui
                                .add_enabled(self.session.is_none(), egui::Button::new("Connect"))
                                .clicked()
                            {
                                self.select_contact(profile.clone());
                                self.connect(ctx);
                                ui.close();
                            }
                            if ui
                                .add_enabled(self.session.is_none(), egui::Button::new("Duplicate"))
                                .clicked()
                            {
                                self.select_contact(profile.duplicate());
                                self.save_profile();
                                ui.close();
                            }
                            if ui
                                .add_enabled(self.session.is_none(), egui::Button::new("Delete"))
                                .clicked()
                            {
                                self.delete_id = Some(profile.id);
                                ui.close();
                            }
                        });
                    }
                });
            });
        self.reveal_active = false;
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let saved = self
            .settings
            .connections
            .iter()
            .any(|profile| profile.id == self.draft.id);
        let mut connect_enter = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.set_max_width(440.0);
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
                            .width(330.0)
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
            ui.horizontal(|ui| {
                ui.add_space(88.0);
                let connect = ui
                    .add_enabled(
                        self.loading_password.is_none() && !self.saving_password,
                        egui::Button::image_and_text(Icon::Play.image(), "Connect")
                            .image_tint_follows_text_color(true)
                            .fill(ACCENT),
                    )
                    .clicked();
                if connect || connect_enter {
                    self.connect(ui.ctx());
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
        });
    }

    fn remember_display(&mut self) {
        if let Some(active) = self.active_profile.as_mut() {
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
        self.last_resize = Some(size);
        if let Some(session) = &self.session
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
                self.connected && self.resize_ready,
                egui::Button::new("Apply resolution"),
            )
            .clicked()
        {
            self.draft.display_mode = DisplayMode::Fit;
            self.request_resize(size);
            self.remember_display();
            ui.close();
        }
        if !self.resize_ready {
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
            self.last_resize = None;
            self.resize_candidate = None;
            self.remember_display();
        }
    }

    fn desktop(&mut self, ui: &mut egui::Ui) {
        let Some(texture) = self.texture.clone() else {
            ui.centered_and_justified(|ui| {
                ui.spinner();
            });
            return;
        };
        let available = ui.available_size();
        if self.draft.display_mode == DisplayMode::Resize && self.connected && self.resize_ready {
            let size = normalized_size(
                (available.x * ui.ctx().pixels_per_point()) as u16,
                (available.y * ui.ctx().pixels_per_point()) as u16,
            );
            if self.last_resize != Some(size) {
                match self.resize_candidate {
                    Some((candidate, since))
                        if candidate == size && since.elapsed() >= Duration::from_millis(400) =>
                    {
                        self.request_resize(size);
                        self.resize_candidate = None;
                    }
                    Some((candidate, _)) if candidate == size => {}
                    _ => self.resize_candidate = Some((size, Instant::now())),
                }
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
        }
        let native = egui::vec2(
            f32::from(self.desktop_size[0]),
            f32::from(self.desktop_size[1]),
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
                mouse_wheel: actual && !self.capture,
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
                if self.connected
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
                    self.capture = true;
                }
                if ui.input(|input| input.key_pressed(egui::Key::F8)) {
                    response.surrender_focus();
                    self.capture = false;
                }
                if !self.connected || !ui.input(|input| input.focused) || !response.has_focus() {
                    self.capture = false;
                }
                let events = if self.capture {
                    ui.input(|input| {
                        let share = self
                            .active_profile
                            .as_ref()
                            .is_some_and(|p| p.share_clipboard);
                        if let Some(session) = &self.session {
                            session.clipboard_focus(self.capture && self.connected);
                        }
                        let has_paste = share
                            && input
                                .events
                                .iter()
                                .any(|event| matches!(event, egui::Event::Paste(_)));
                        let events: Vec<_> = input
                            .events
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
                        if has_paste && let Some(session) = &self.session {
                            for event in &input.events {
                                if let egui::Event::Paste(text) = event
                                    && let Err(error) = session.paste(text.clone())
                                {
                                    self.notice = Some(error.to_string());
                                }
                            }
                        }
                        self.input
                            .translate(&events, input.modifiers, rect, self.desktop_size)
                    })
                } else {
                    if let Some(session) = &self.session {
                        session.clipboard_focus(false);
                    }
                    self.input.release()
                };
                self.send(events);
                if self.capture
                    && self.connected
                    && let Some(position) = ui
                        .input(|input| input.pointer.hover_pos())
                        .filter(|pos| visible.contains(*pos))
                {
                    match &self.cursor {
                        RemoteCursor::Default => {}
                        RemoteCursor::Hidden => ui.ctx().set_cursor_icon(egui::CursorIcon::None),
                        RemoteCursor::Bitmap(pointer) => {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
                            if let Some(texture) = &self.cursor_texture {
                                let scale = egui::vec2(
                                    rect.width() / f32::from(self.desktop_size[0]),
                                    rect.height() / f32::from(self.desktop_size[1]),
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
        if self.certificate.is_none() {
            return;
        }
        let mut decision = None;
        egui::Modal::new(egui::Id::new("certificate")).show(ctx, |ui| {
            ui.set_width(480.0);
            let cert = self.certificate.as_ref().expect("certificate is present");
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
                ui.checkbox(&mut self.remember_certificate, "Remember for this server");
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
            && let Some(cert) = self.certificate.take()
        {
            if accepted && self.remember_certificate {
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

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);
        if self.import_result.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if !self.capture
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::K))
        {
            self.sidebar_visible = true;
            self.focus_search = true;
        }
        if self.connected
            && ctx.input_mut(|input| {
                input.consume_key(
                    egui::Modifiers::CTRL | egui::Modifiers::ALT,
                    egui::Key::Enter,
                )
            })
        {
            self.fullscreen = !self.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        }
        if self.session.is_none() && self.import_result.is_none() {
            let paths: Vec<_> = ctx.input(|input| {
                input
                    .raw
                    .dropped_files
                    .iter()
                    .filter_map(|file| file.path.clone())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "remmina"))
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
        // Lay out the sidebar first so it fills the entire window height;
        // the session toolbar belongs to the remote-desktop pane only.
        if self.sidebar_visible {
            self.sidebar(ctx);
        }
        egui::TopBottomPanel::top("session_toolbar")
            .frame(
                egui::Frame::new()
                    .fill(SIDEBAR)
                    .inner_margin(egui::Margin::symmetric(10, 6)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if Icon::Menu.button(ui, "Toggle connections").clicked() {
                        self.sidebar_visible = !self.sidebar_visible;
                    }
                    if self.session.is_some() {
                        ui.label(RichText::new(&self.session_title).strong());
                        if !self.connected {
                            ui.spinner();
                            ui.label(RichText::new(&self.status).small().color(MUTED));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if Icon::Close
                                .button(
                                    ui,
                                    if self.connected {
                                        "Disconnect"
                                    } else {
                                        "Cancel"
                                    },
                                )
                                .clicked()
                            {
                                self.disconnect();
                            }
                            if self.connected {
                                let (icon, tooltip) = if self.fullscreen {
                                    (Icon::Minimize, "Exit fullscreen")
                                } else {
                                    (Icon::Maximize, "Fullscreen")
                                };
                                if icon.button(ui, tooltip).clicked() {
                                    self.fullscreen = !self.fullscreen;
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(
                                        self.fullscreen,
                                    ));
                                }
                                let keys = Icon::Keyboard.button(ui, "Remote keys");
                                egui::Popup::menu(&keys).show(|ui| {
                                    if ui.button("Ctrl+Alt+Del").clicked() {
                                        let events = self.input.ctrl_alt_delete();
                                        self.send(events);
                                        ui.close();
                                    }
                                    if ui.button("Alt+Tab").clicked() {
                                        let events = self.input.shortcut(&[0x38, 0x0f]);
                                        self.send(events);
                                        ui.close();
                                    }
                                    if ui.button("Windows / Super").clicked() {
                                        let events = self.input.shortcut(&[0xe05b]);
                                        self.send(events);
                                        ui.close();
                                    }
                                    if ui.button("Release keyboard (F8)").clicked() {
                                        self.capture = false;
                                        let events = self.input.release();
                                        self.send(events);
                                        ui.close();
                                    }
                                });
                                ui.menu_button(
                                    format!("{} × {}", self.desktop_size[0], self.desktop_size[1]),
                                    |ui| self.display_controls(ui),
                                );
                                if self.capture {
                                    ui.label(RichText::new("F8").small().color(ACCENT_LIGHT))
                                        .on_hover_text("Release keyboard");
                                }
                            }
                        });
                    }
                });
            });
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BACKGROUND)
                    .inner_margin(if self.session.is_some() { 8 } else { 20 }),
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
                if let Some(message) = self.notice.clone() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(&message);
                        if Icon::Close.button(ui, "Dismiss").clicked() {
                            self.notice = None;
                        }
                    });
                    ui.add_space(8.0);
                }
                if self.session.is_some() {
                    self.desktop(ui);
                } else {
                    self.editor(ui);
                }
            });
        self.certificate_dialog(ctx);
        self.delete_dialog(ctx);
        self.import_dialog(ctx);
        if self.fullscreen && self.session.is_none() {
            self.fullscreen = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
    }
}

fn field(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str) -> egui::Response {
    ui.label(label);
    let response = ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .margin(egui::Margin::symmetric(8, 7))
            .desired_width(330.0),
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
            .margin(egui::Margin::symmetric(8, 7))
            .desired_width(330.0),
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
        assert!(app.session.is_none());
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
            assert!(app.session.is_none());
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
        assert!(app.session.is_none());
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
        assert!(app.session.is_none());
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
