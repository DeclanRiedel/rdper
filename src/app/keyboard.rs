//! Local navigation and commands own input until completion or explicit cancellation.
//! Remote capture is a separate input owner; local chords never inspect its text.
use super::*;
use crate::commands::{Command, ENTRIES, Leader};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Surface {
    #[default]
    Contacts,
    Right,
}

#[derive(Default)]
pub(super) struct Keyboard {
    pub leader: Leader,
    pub palette: Option<Palette>,
    pub help: bool,
    pub display: bool,
    pub surface: Surface,
    pub insert_mode: bool,
    pub origin: Option<egui::Id>,
    pub editor_origin: Option<egui::Id>,
    pub search_origin: Option<SearchOrigin>,
    pub enter_remote: Option<Uuid>,
    pub remote_input: Option<RemoteInput>,
    pub inhibit_remote: bool,
    pub interrupted_frame: bool,
    pub pending_g: bool,
    pub held: std::collections::BTreeSet<egui::Key>,
    pub hint_rect: Option<egui::Rect>,
}
pub(super) struct RemoteInput {
    pub id: Uuid,
    pub events: Vec<egui::Event>,
    pub modifiers: egui::Modifiers,
}

pub(super) struct Palette {
    query: String,
    selected: usize,
    focus: bool,
}
pub(super) struct SearchOrigin {
    query: String,
    draft: Profile,
    focus: Option<egui::Id>,
    surface: Surface,
    insert_mode: bool,
}

pub(super) fn keyboard_event(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key { .. }
            | egui::Event::Text(_)
            | egui::Event::Paste(_)
            | egui::Event::Copy
            | egui::Event::Cut
            | egui::Event::Ime(_)
    )
}
fn character(key: egui::Key, shift: bool) -> Option<char> {
    use egui::Key;
    let value = match key {
        Key::Space => ' ',
        Key::Colon => ':',
        Key::Semicolon if shift => ':',
        Key::Questionmark => '?',
        Key::Slash if shift => '?',
        Key::Slash => '/',
        Key::OpenBracket => '[',
        Key::CloseBracket => ']',
        Key::A => 'a',
        Key::B => 'b',
        Key::C => 'c',
        Key::D => 'd',
        Key::E => 'e',
        Key::F => 'f',
        Key::G if shift => 'G',
        Key::G => 'g',
        Key::H => 'h',
        Key::I => 'i',
        Key::J => 'j',
        Key::K => 'k',
        Key::L => 'l',
        Key::M => 'm',
        Key::N => 'n',
        Key::O => 'o',
        Key::P => 'p',
        Key::Q => 'q',
        Key::R => 'r',
        Key::S => 's',
        Key::T => 't',
        Key::U => 'u',
        Key::V => 'v',
        Key::W => 'w',
        Key::X => 'x',
        Key::Y => 'y',
        Key::Z => 'z',
        _ => return None,
    };
    Some(if shift && value.is_ascii_alphabetic() {
        value.to_ascii_uppercase()
    } else {
        value
    })
}
fn text_focus(ctx: &egui::Context) -> Option<egui::Id> {
    ctx.memory(|memory| memory.focused())
        .filter(|id| egui::TextEdit::load_state(ctx, *id).is_some())
}
fn surrender(ctx: &egui::Context) {
    if let Some(id) = ctx.memory(|memory| memory.focused()) {
        ctx.memory_mut(|memory| memory.surrender_focus(id));
    }
}

impl App {
    pub(super) fn command_unavailable(&self, command: Command) -> Option<String> {
        use Command::*;
        let writable = self.storage_error.is_none() && self.store.is_some();
        let saved = self
            .settings
            .connections
            .iter()
            .any(|profile| profile.id == self.draft.id);
        let open = self.remote.active_profile.is_some();
        let live = self.remote.session.is_some();
        let selected_open = self.background.iter().any(|desktop| {
            desktop
                .active_profile
                .as_ref()
                .is_some_and(|p| p.id == self.draft.id)
        }) || open;
        let reason = match command {
            NewContact | SaveContact | DuplicateContact | FavoriteContact | DeleteContact
            | ImportContacts | SortName | SortRecent
                if !writable =>
            {
                Some("Fix configuration storage before changing contacts.")
            }
            SaveContact if self.saving_password => Some("Wait for the password vault."),
            SaveContact | EditContact | ToggleOptions if live => {
                Some("Close this connection before editing its contact.")
            }
            DuplicateContact | FavoriteContact | DeleteContact if !saved => {
                Some("Select a saved contact.")
            }
            DeleteContact if selected_open => {
                Some("Close this contact's session view before deleting it.")
            }
            ImportContacts if self.import_result.is_some() => Some("An import is already running."),
            ExportContacts if self.export_result.is_some() => Some("An export is already running."),
            ExportContacts if self.settings.connections.is_empty() => {
                Some("There are no saved contacts to export.")
            }
            Connect if live && !self.remote.connected => {
                Some("Wait for the connection to finish opening.")
            }
            Connect if !live && !writable => Some("Fix configuration storage before connecting."),
            Connect if !live && self.background.len() >= MAX_SESSIONS => {
                Some("Close a connection before opening another (limit 8).")
            }
            Connect if self.loading_password.is_some() || self.saving_password => {
                Some("Wait for the password vault.")
            }
            CloseSession if !open => Some("There is no selected connection to close."),
            Reconnect if !live => Some("Open a connection first."),
            NextSession | PreviousSession
                if self
                    .open_contacts()
                    .iter()
                    .all(|profile| profile.id == self.draft.id) =>
            {
                Some("There is no other open session.")
            }
            EnterRemote | ToggleFullscreen | DisplaySettings | FitDesktop | ActualSize
            | CtrlAltDelete | AltTab | SuperKey
                if !self.remote.connected =>
            {
                Some("Connect to a server first.")
            }
            ResizeDesktop if !self.remote.connected || !self.remote.resize_ready => {
                Some("This connection does not support live remote resizing.")
            }
            _ => None,
        };
        reason.map(str::to_owned).or_else(|| {
            if matches!(command, Connect | SaveContact) && !live {
                self.draft.validate().err().map(|error| error.to_string())
            } else {
                None
            }
        })
    }

    fn matching_contacts(&self) -> Vec<Profile> {
        let query = self.search.to_lowercase();
        let mut profiles: Vec<_> = self
            .settings
            .connections
            .iter()
            .filter(|profile| {
                format!("{} {} {}", profile.name, profile.address, profile.username)
                    .to_lowercase()
                    .contains(&query)
            })
            .cloned()
            .collect();
        crate::contacts::sort(&mut profiles, self.settings.contact_sort);
        profiles
    }
    fn open_contacts(&self) -> Vec<Profile> {
        let mut profiles: Vec<_> = self
            .settings
            .connections
            .iter()
            .filter(|profile| {
                self.remote
                    .active_profile
                    .as_ref()
                    .is_some_and(|active| active.id == profile.id)
                    || self.background.iter().any(|desktop| {
                        desktop
                            .active_profile
                            .as_ref()
                            .is_some_and(|active| active.id == profile.id)
                    })
            })
            .cloned()
            .collect();
        crate::contacts::sort(&mut profiles, self.settings.contact_sort);
        profiles
    }
    fn move_contact(&mut self, offset: isize, edge: Option<bool>) {
        let profiles = self.matching_contacts();
        if profiles.is_empty() {
            return;
        }
        let current = profiles
            .iter()
            .position(|profile| profile.id == self.draft.id);
        let index = match edge {
            Some(false) => 0,
            Some(true) => profiles.len() - 1,
            None => current.map_or(if offset < 0 { profiles.len() - 1 } else { 0 }, |index| {
                index.saturating_add_signed(offset).min(profiles.len() - 1)
            }),
        };
        let origin = self.keys.search_origin.take();
        self.select_contact(profiles[index].clone());
        self.keys.search_origin = origin;
        self.remote.reveal_active = true;
        self.keys.surface = Surface::Contacts;
    }
    fn cycle_session(&mut self, offset: isize) {
        let profiles = self.open_contacts();
        if profiles.is_empty() {
            return;
        }
        let current = profiles
            .iter()
            .position(|profile| profile.id == self.draft.id);
        let index = current.map_or(if offset < 0 { profiles.len() - 1 } else { 0 }, |index| {
            (index as isize + offset).rem_euclid(profiles.len() as isize) as usize
        });
        self.select_contact(profiles[index].clone());
        self.keys.surface = Surface::Right;
        self.remote.reveal_active = true;
    }
    fn start_leader(&mut self, ctx: &egui::Context) {
        self.remote.release();
        self.keys.enter_remote = None;
        if self.keys.leader.prefix.is_none() {
            self.keys.origin = ctx.memory(|memory| memory.focused());
        }
        self.keys.leader.start();
        self.keys.pending_g = false;
        self.keys.inhibit_remote = true;
        self.focus_host = false;
        self.focus_password = false;
        self.focus_search = false;
        surrender(ctx);
    }
    pub(super) fn restore_command_focus(&mut self, ctx: &egui::Context) {
        if let Some(id) = self.keys.origin.take() {
            ctx.memory_mut(|memory| memory.request_focus(id));
        }
    }
    fn focus_contacts(&mut self, ctx: &egui::Context) {
        self.remote.release();
        self.keys.enter_remote = None;
        self.sidebar_visible = true;
        self.focus_host = false;
        self.focus_password = false;
        self.focus_search = false;
        self.keys.surface = Surface::Contacts;
        self.keys.insert_mode = false;
        surrender(ctx);
    }
    fn begin_search(&mut self, ctx: &egui::Context, origin: Option<egui::Id>) {
        if self.keys.search_origin.is_none() {
            self.keys.search_origin = Some(SearchOrigin {
                query: self.search.clone(),
                draft: self.draft.clone(),
                focus: origin,
                surface: self.keys.surface,
                insert_mode: self.keys.insert_mode,
            });
        }
        self.focus_contacts(ctx);
        self.focus_search = true;
    }
    fn cancel_search(&mut self, ctx: &egui::Context) {
        if let Some(origin) = self.keys.search_origin.take() {
            self.select_contact(origin.draft);
            self.search = origin.query;
            self.keys.surface = origin.surface;
            self.keys.insert_mode = origin.insert_mode;
            if let Some(id) = origin.focus {
                ctx.memory_mut(|memory| memory.request_focus(id));
            } else {
                surrender(ctx);
            }
        } else {
            surrender(ctx);
        }
        self.focus_search = false;
    }
    fn dismiss_keyboard_surface(&mut self, ctx: &egui::Context) {
        if self.keys.leader.prefix.is_some() {
            self.keys.leader.cancel();
            self.restore_command_focus(ctx);
        } else if self.keys.palette.take().is_some() || std::mem::take(&mut self.keys.help) {
            self.restore_command_focus(ctx);
        } else if self.remote.certificate.is_some() {
            if let Some(challenge) = self.remote.certificate.take() {
                let _ = challenge.reply.send(false);
            }
            self.disconnect();
            self.restore_command_focus(ctx);
        } else if self.delete_id.is_some() {
            if self.pending_delete.is_none() {
                self.delete_id = None;
                self.restore_command_focus(ctx);
            }
        } else if self.trust_open || self.import_path.is_some() || self.export_path.is_some() {
            self.trust_open = false;
            self.import_path = None;
            self.export_path = None;
            self.restore_command_focus(ctx);
        } else if self.keys.search_origin.is_some()
            || ctx.memory(|memory| memory.focused()) == Some(egui::Id::new("contact_search"))
        {
            self.cancel_search(ctx);
        } else if let Some(id) =
            text_focus(ctx).or(self.keys.editor_origin.filter(|_| self.keys.insert_mode))
        {
            self.keys.editor_origin = Some(id);
            self.keys.insert_mode = false;
            self.keys.surface = Surface::Right;
            surrender(ctx);
        } else if self.drawer_open() {
            self.close_drawer(ctx);
            self.restore_command_focus(ctx);
        } else {
            self.focus_contacts(ctx);
        }
        self.keys.pending_g = false;
        self.keys.enter_remote = None;
        self.keys.inhibit_remote = true;
        self.focus_host = false;
        self.focus_password = false;
    }

    pub(super) fn run_command(&mut self, command: Command, ctx: &egui::Context) {
        if let Some(reason) = self.command_unavailable(command) {
            self.notice = Some(reason);
            if self.keys.palette.is_none() {
                self.keys.leader.cancel();
                self.restore_command_focus(ctx);
            }
            self.keys.inhibit_remote = true;
            return;
        }
        let origin = self
            .keys
            .origin
            .take()
            .or_else(|| ctx.memory(|memory| memory.focused()));
        self.keys.leader.cancel();
        self.keys.palette = None;
        self.keys.help = false;
        self.keys.display = false;
        self.keys.pending_g = false;
        self.keys.enter_remote = None;
        self.keys.inhibit_remote = true;
        use Command::*;
        let mut restore = true;
        match command {
            FindContacts => {
                self.begin_search(ctx, origin);
                restore = false;
            }
            Palette => {
                self.remote.release();
                self.keys.palette = Some(self::Palette {
                    query: String::new(),
                    selected: 0,
                    focus: true,
                });
                self.keys.origin = origin;
                surrender(ctx);
                restore = false;
            }
            Help => {
                self.remote.release();
                self.keys.help = true;
                self.keys.origin = origin;
                surrender(ctx);
                restore = false;
            }
            FocusContacts => {
                self.focus_contacts(ctx);
                restore = false;
            }
            FocusRight => {
                self.keys.insert_mode = false;
                self.remote.release();
                self.keys.surface = Surface::Right;
                surrender(ctx);
                restore = false;
            }
            EnterRemote => {
                self.close_drawer(ctx);
                self.keys.insert_mode = false;
                surrender(ctx);
                self.keys.surface = Surface::Right;
                self.keys.enter_remote = Some(self.draft.id);
                restore = false;
            }
            NewContact => {
                self.select_contact(Profile::default());
                self.open_contact_drawer();
                self.keys.insert_mode = true;
                self.focus_host = true;
                self.keys.surface = Surface::Right;
                restore = false;
            }
            EditContact => {
                self.open_contact_drawer();
                self.keys.insert_mode = true;
                self.focus_host = true;
                self.keys.surface = Surface::Right;
                restore = false;
            }
            SaveContact => {
                self.save_profile();
            }
            DuplicateContact => {
                self.select_contact(self.draft.duplicate());
                self.open_contact_drawer();
                self.keys.insert_mode = true;
                self.save_profile();
                self.focus_host = true;
                self.keys.surface = Surface::Right;
                restore = false;
            }
            FavoriteContact => self.toggle_favorite(self.draft.id),
            DeleteContact => {
                self.remote.release();
                self.delete_id = Some(self.draft.id);
                self.keys.origin = origin;
                surrender(ctx);
                restore = false;
            }
            ImportContacts => {
                self.remote.release();
                self.import_path =
                    Some(crate::import::default_path().to_string_lossy().into_owned());
                self.keys.origin = origin;
                surrender(ctx);
                restore = false;
            }
            ExportContacts => {
                self.remote.release();
                let base = directories::UserDirs::new()
                    .and_then(|dirs| dirs.download_dir().map(std::path::Path::to_owned))
                    .or_else(|| directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_owned()))
                    .unwrap_or_default();
                self.export_path = Some(
                    base.join("rdper-contacts.json")
                        .to_string_lossy()
                        .into_owned(),
                );
                self.keys.origin = origin;
                surrender(ctx);
                restore = false;
            }
            ServerTrust => {
                self.show_trust(
                    crate::config::Endpoint::parse(&self.draft.address)
                        .ok()
                        .map(|endpoint| endpoint.key()),
                );
                self.keys.origin = origin;
                surrender(ctx);
                restore = false;
            }
            SortName | SortRecent => {
                let previous = self.settings.contact_sort;
                self.settings.contact_sort = if command == SortName {
                    crate::contacts::Sort::Name
                } else {
                    crate::contacts::Sort::Recent
                };
                if let Err(error) = self.persist() {
                    self.settings.contact_sort = previous;
                    self.notice = Some(format!("Could not save sorting: {error:#}"));
                }
            }
            Connect => {
                self.keys.insert_mode = false;
                if self.remote.connected {
                    self.close_drawer(ctx);
                    self.keys.enter_remote = Some(self.draft.id);
                } else {
                    self.connect(ctx);
                    if self.remote.session.is_some() || self.pending_reconnect {
                        self.contact_drawer = false;
                        self.keys.enter_remote = Some(self.draft.id);
                    }
                }
                self.keys.surface = Surface::Right;
                surrender(ctx);
                restore = false;
            }
            CloseSession => {
                self.keys.insert_mode = false;
                self.disconnect();
                self.keys.surface = Surface::Contacts;
                restore = false;
                surrender(ctx);
            }
            Reconnect => {
                self.reconnect();
                self.keys.surface = Surface::Right;
                restore = false;
            }
            NextSession => {
                self.cycle_session(1);
                restore = false;
                surrender(ctx);
            }
            PreviousSession => {
                self.cycle_session(-1);
                restore = false;
                surrender(ctx);
            }
            ToggleSidebar => self.sidebar_visible = !self.sidebar_visible,
            ToggleOptions => {
                self.open_contact_drawer();
                self.options_open = !self.options_open;
                self.keys.surface = Surface::Right;
            }
            ToggleFullscreen => {
                self.fullscreen = !self.fullscreen;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
            }
            DisplaySettings => {
                self.remote.release();
                self.contact_drawer = false;
                self.keys.remote_input = None;
                self.keys.display = true;
                self.keys.origin = origin;
                surrender(ctx);
                restore = false;
            }
            FitDesktop | ActualSize | ResizeDesktop => {
                self.draft.display_mode = match command {
                    FitDesktop => DisplayMode::Fit,
                    ActualSize => DisplayMode::Actual,
                    _ => DisplayMode::Resize,
                };
                self.remote.last_resize = None;
                self.remote.resize_candidate = None;
                self.remember_display();
            }
            CtrlAltDelete => {
                let events = self.remote.input.ctrl_alt_delete();
                self.send(events);
            }
            AltTab => {
                let events = self.remote.input.shortcut(&[0x38, 0x0f]);
                self.send(events);
            }
            SuperKey => {
                let events = self.remote.input.shortcut(&[0xe05b]);
                self.send(events);
            }
        }
        if restore && let Some(id) = origin {
            ctx.memory_mut(|memory| memory.request_focus(id));
        }
        ctx.request_repaint();
    }

    pub(super) fn keyboard_input(&mut self, ctx: &egui::Context) {
        self.keys.inhibit_remote = false;
        self.keys.remote_input = None;
        // Shifted punctuation can change logical key identity before key-up.
        // Physical ownership also supplies repeat flags for the command language.
        ctx.input_mut(|input| {
            for event in &mut input.events {
                if let egui::Event::Key {
                    key,
                    physical_key,
                    pressed,
                    repeat,
                    ..
                } = event
                {
                    let key = physical_key.unwrap_or(*key);
                    if *pressed {
                        *repeat = !self.keys.held.insert(key);
                    } else {
                        self.keys.held.remove(&key);
                    }
                }
            }
        });
        if std::mem::take(&mut self.keys.interrupted_frame) {
            self.keys.inhibit_remote = true;
            if ctx.input(|input| {
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key {
                            key: egui::Key::F8,
                            pressed: true,
                            ..
                        }
                    )
                })
            }) {
                self.keys.enter_remote = None;
                self.keys.insert_mode = false;
                self.remote.release();
                surrender(ctx);
            }
            ctx.input_mut(|input| input.events.retain(|event| !keyboard_event(event)));
            return;
        }
        if !ctx.input(|input| input.focused) {
            self.keys.leader.cancel();
            self.keys.palette = None;
            self.keys.help = false;
            self.keys.origin = None;
            self.keys.pending_g = false;
            self.keys.held.clear();
            self.keys.enter_remote = None;
            self.remote.release();
            ctx.input_mut(|input| input.events.retain(|event| !keyboard_event(event)));
            return;
        }
        if !self.remote.capture
            && self.keys.enter_remote.is_none()
            && !self.modal_open()
            && self.keys.leader.prefix.is_none()
            && let Some(id) = text_focus(ctx)
        {
            self.keys.insert_mode = true;
            self.keys.editor_origin = Some(id);
            if id != egui::Id::new("contact_search") {
                self.keys.search_origin = None;
            }
        }
        let events = ctx.input_mut(|input| std::mem::take(&mut input.events));
        if self.remote.capture
            || (self.keys.enter_remote.is_some()
                && events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key {
                            key: egui::Key::F8,
                            pressed: true,
                            ..
                        }
                    )
                }))
        {
            if events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::F8,
                        pressed: true,
                        ..
                    }
                )
            }) {
                self.remote.release();
                self.keys.surface = Surface::Right;
                self.keys.insert_mode = false;
                self.keys.enter_remote = None;
                self.keys.inhibit_remote = true;
                surrender(ctx);
                ctx.input_mut(|input| {
                    input.events = events
                        .into_iter()
                        .filter(|event| !keyboard_event(event))
                        .collect()
                });
            } else {
                let mut remaining = Vec::new();
                for event in events {
                    if matches!(&event,egui::Event::Key {key:egui::Key::Enter,pressed:true,modifiers,..} if modifiers.ctrl && modifiers.alt)
                    {
                        self.fullscreen = !self.fullscreen;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
                    } else {
                        remaining.push(event);
                    }
                }
                ctx.input_mut(|input| {
                    input.events = remaining
                        .iter()
                        .filter(|event| !keyboard_event(event))
                        .cloned()
                        .collect()
                });
                if let Some(profile) = &self.remote.active_profile {
                    self.keys.remote_input = Some(RemoteInput {
                        id: profile.id,
                        events: remaining,
                        modifiers: ctx.input(|input| input.modifiers),
                    });
                }
            }
            return;
        }
        if self.keys.enter_remote.is_some() {
            ctx.input_mut(|input| {
                input.events = events
                    .into_iter()
                    .filter(|event| !keyboard_event(event))
                    .collect()
            });
            return;
        }
        let outside = ctx.input(|input| {
            input.pointer.any_pressed()
                && input.pointer.interact_pos().is_some_and(|position| {
                    !self
                        .keys
                        .hint_rect
                        .is_some_and(|rect| rect.contains(position))
                })
        });
        let mut remaining = Vec::new();
        let mut finished = false;
        if outside && self.keys.leader.prefix.is_some() {
            self.keys.leader.cancel();
            self.keys.origin = None;
            self.keys.inhibit_remote = true;
            finished = true;
        }
        for event in events {
            if !keyboard_event(&event) {
                remaining.push(event);
                continue;
            }
            if finished {
                continue;
            }
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                repeat,
                ..
            } = &event
            else {
                if self.keys.leader.prefix.is_none()
                    && (text_focus(ctx).is_some()
                        || self.modal_open()
                        || ctx.input(|input| input.pointer.any_pressed()))
                {
                    remaining.push(event);
                }
                continue;
            };
            let (key, modifiers, repeat) = (*key, *modifiers, *repeat);
            if key == egui::Key::Escape && !egui::Popup::is_any_open(ctx) {
                self.dismiss_keyboard_surface(ctx);
                finished = true;
                continue;
            }
            if self.keys.leader.prefix.is_some() {
                if !repeat {
                    if key == egui::Key::Backspace {
                        if self.keys.leader.back() {
                            self.restore_command_focus(ctx);
                            finished = true;
                        }
                    } else if !modifiers.ctrl && !modifiers.command && !modifiers.alt {
                        if let Some(key) = character(key, modifiers.shift) {
                            if let Some(command) = self.keys.leader.feed(key) {
                                self.run_command(command, ctx);
                                finished = true;
                            }
                        } else {
                            self.keys.leader.invalid = true;
                        }
                    }
                }
                self.keys.inhibit_remote = true;
                continue;
            }
            if self.keys.palette.is_some() {
                let direction = match key {
                    egui::Key::ArrowDown => 1,
                    egui::Key::ArrowUp => -1,
                    egui::Key::N if modifiers.ctrl => 1,
                    egui::Key::P if modifiers.ctrl => -1,
                    _ => 0,
                };
                if direction != 0 {
                    let palette = self.keys.palette.as_mut().unwrap();
                    let count = ENTRIES
                        .iter()
                        .filter(|entry| entry.matches(&palette.query))
                        .count();
                    palette.selected = palette
                        .selected
                        .saturating_add_signed(direction)
                        .min(count.saturating_sub(1));
                } else if key == egui::Key::Enter {
                    let palette = self.keys.palette.as_ref().unwrap();
                    if let Some(entry) = ENTRIES
                        .iter()
                        .filter(|entry| entry.matches(&palette.query))
                        .nth(palette.selected)
                    {
                        self.run_command(entry.command, ctx);
                    }
                    finished = true;
                } else {
                    remaining.push(event);
                }
                continue;
            }
            if self.modal_open() || egui::Popup::is_any_open(ctx) {
                remaining.push(event);
                continue;
            }
            let control = modifiers.ctrl || modifiers.command;
            if key == egui::Key::Enter && modifiers.ctrl && modifiers.alt && self.remote.connected {
                self.run_command(Command::ToggleFullscreen, ctx);
                finished = true;
                continue;
            }
            if control && !modifiers.alt && !modifiers.shift && key == egui::Key::K {
                self.start_leader(ctx);
                continue;
            }
            if ctx.memory(|memory| memory.focused()) == Some(egui::Id::new("contact_search")) {
                match key {
                    egui::Key::ArrowDown => self.move_contact(1, None),
                    egui::Key::ArrowUp => self.move_contact(-1, None),
                    egui::Key::Enter => {
                        let profiles = self.matching_contacts();
                        if let Some(profile) = profiles
                            .iter()
                            .find(|profile| profile.id == self.draft.id)
                            .or(profiles.first())
                        {
                            self.select_contact(profile.clone());
                            self.run_command(Command::Connect, ctx);
                        } else {
                            self.notice = Some("No matching contacts.".into());
                        }
                        finished = true;
                    }
                    _ => remaining.push(event),
                }
                continue;
            }
            if self.keys.insert_mode
                || text_focus(ctx).is_some()
                || ctx.input(|input| input.pointer.any_pressed())
            {
                remaining.push(event);
                continue;
            }
            if control && !modifiers.alt && !modifiers.shift && key == egui::Key::W {
                self.start_leader(ctx);
                self.keys.leader.feed('w');
                continue;
            }
            if control || modifiers.alt {
                remaining.push(event);
                continue;
            }
            let letter = character(key, modifiers.shift);
            if self.keys.pending_g {
                self.keys.pending_g = false;
                if letter == Some('g') {
                    self.move_contact(0, Some(false));
                }
                continue;
            }
            match (key, letter) {
                (egui::Key::ArrowDown, _) | (_, Some('j')) => self.move_contact(1, None),
                (egui::Key::ArrowUp, _) | (_, Some('k')) => self.move_contact(-1, None),
                (egui::Key::Home, _) => self.move_contact(0, Some(false)),
                (egui::Key::End, _) | (_, Some('G')) => self.move_contact(0, Some(true)),
                (_, Some('g')) => self.keys.pending_g = true,
                (_, Some(' ')) if !repeat => self.start_leader(ctx),
                (_, Some(':')) if !repeat => {
                    self.run_command(Command::Palette, ctx);
                    finished = true;
                }
                (_, Some('?')) if !repeat => {
                    self.run_command(Command::Help, ctx);
                    finished = true;
                }
                (_, Some('/')) if !repeat => {
                    self.run_command(Command::FindContacts, ctx);
                    finished = true;
                }
                (_, Some('[')) => self.run_command(Command::PreviousSession, ctx),
                (_, Some(']')) => self.run_command(Command::NextSession, ctx),
                (_, Some('h')) | (egui::Key::ArrowLeft, _) => self.focus_contacts(ctx),
                (egui::Key::Tab, _) => {
                    if self.keys.surface == Surface::Contacts {
                        self.run_command(Command::FocusRight, ctx);
                    } else {
                        self.focus_contacts(ctx);
                    }
                }
                (_, Some('i')) if !repeat => {
                    if self.remote.connected {
                        self.run_command(Command::EnterRemote, ctx);
                    } else if let Some(id) = self.keys.editor_origin {
                        self.open_contact_drawer();
                        self.keys.insert_mode = true;
                        ctx.memory_mut(|memory| memory.request_focus(id));
                    } else {
                        self.run_command(Command::EditContact, ctx);
                    }
                    finished = true;
                }
                (egui::Key::Enter, _) | (egui::Key::ArrowRight, _) | (_, Some('l')) if !repeat => {
                    self.run_command(Command::Connect, ctx);
                    finished = true;
                }
                _ => remaining.push(event),
            }
        }
        ctx.input_mut(|input| input.events = remaining);
    }

    pub(super) fn command_menu_item(&mut self, ui: &mut egui::Ui, command: Command) {
        let entry = command.entry();
        let reason = self.command_unavailable(command);
        let selected = matches!(command, Command::SortName)
            && self.settings.contact_sort == crate::contacts::Sort::Name
            || matches!(command, Command::SortRecent)
                && self.settings.contact_sort == crate::contacts::Sort::Recent;
        let response = ui.add_enabled(
            reason.is_none(),
            egui::Button::new(entry.label).selected(selected),
        );
        let response = response.on_hover_text(reason.unwrap_or_else(|| entry.shortcut()));
        if response.clicked() {
            self.run_command(command, ui.ctx());
            ui.close();
        }
    }

    pub(super) fn keyboard_ui(&mut self, ctx: &egui::Context) {
        if self.keys.palette.is_some() {
            let mut chosen = None;
            let mut close = false;
            egui::Modal::new(egui::Id::new("command_palette")).show(ctx, |ui| {
                ui.set_width(500.0_f32.min(ctx.content_rect().width() - 48.0));
                let palette = self.keys.palette.as_mut().unwrap();
                let search = ui.add(
                    egui::TextEdit::singleline(&mut palette.query)
                        .id(egui::Id::new("command_search"))
                        .hint_text("Find a command")
                        .char_limit(256)
                        .desired_width(f32::INFINITY),
                );
                if palette.focus {
                    search.request_focus();
                    palette.focus = false;
                }
                if search.changed() {
                    palette.selected = 0;
                }
                let query = palette.query.clone();
                let selected = palette.selected;
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 160.0).clamp(80.0, 360.0))
                    .show(ui, |ui| {
                        let mut count = 0;
                        for (index, entry) in ENTRIES
                            .iter()
                            .filter(|entry| entry.matches(&query))
                            .enumerate()
                        {
                            count += 1;
                            let reason = self.command_unavailable(entry.command);
                            let response = ui.add_enabled(
                                reason.is_none(),
                                egui::Button::new(entry.label)
                                    .shortcut_text(
                                        RichText::new(entry.shortcut()).small().monospace(),
                                    )
                                    .selected(index == selected)
                                    .min_size(egui::vec2(ui.available_width(), 28.0)),
                            );
                            if index == selected {
                                response.scroll_to_me(Some(egui::Align::Center));
                            }
                            if response.clicked() {
                                chosen = Some(entry.command);
                            }
                            if let Some(reason) = reason {
                                if index == selected {
                                    ui.label(RichText::new(&reason).small().color(MUTED));
                                }
                                response.on_hover_text(reason);
                            }
                        }
                        if count == 0 {
                            ui.label(RichText::new("No matching commands").color(MUTED));
                        }
                    });
                close = ui.small_button("Close · Esc").clicked();
            });
            if close {
                self.dismiss_keyboard_surface(ctx);
            }
            if let Some(command) = chosen {
                self.run_command(command, ctx);
            }
        } else if self.keys.help {
            let mut close = false;
            egui::Modal::new(egui::Id::new("keyboard_reference")).show(ctx, |ui| {
                ui.set_width(540.0_f32.min(ctx.content_rect().width() - 48.0));
                ui.label("j/k  move · gg/G  first/last · Enter/l  connect · i  edit · /  find");
                ui.label(
                    "Space  commands · Ctrl+K  commands while typing · :  palette · Esc  back",
                );
                ui.label("F8  release remote keyboard · [/]  switch sessions · Ctrl+W h/l  panes");
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 200.0).clamp(80.0, 340.0))
                    .show(ui, |ui| {
                        for entry in ENTRIES {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(entry.shortcut())
                                        .monospace()
                                        .color(ACCENT_LIGHT),
                                );
                                ui.label(entry.label);
                            });
                        }
                    });
                close = ui.small_button("Close · Esc").clicked();
            });
            if close {
                self.dismiss_keyboard_surface(ctx);
            }
        }
        let Some(prefix) = self.keys.leader.prefix.clone() else {
            self.keys.hint_rect = None;
            return;
        };
        let hints = self.keys.leader.hints();
        let mut choice = None;
        let mut cancel = false;
        let response=egui::Area::new(egui::Id::new("leader_hints")).anchor(egui::Align2::CENTER_BOTTOM,egui::vec2(0.0,-12.0)).order(egui::Order::Foreground).show(ctx,|ui| {
            egui::Frame::new().fill(SIDEBAR).stroke(egui::Stroke::new(1.0,ACCENT)).inner_margin(8).corner_radius(4).show(ui,|ui| {
                ui.set_width((ctx.content_rect().width()-48.0).max(180.0));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Space {}",prefix.chars().map(|key|key.to_string()).collect::<Vec<_>>().join(" "))).monospace().color(if self.keys.leader.invalid {Color32::from_rgb(235,157,140)}else{ACCENT_LIGHT})).on_hover_text("Backspace goes up; Esc cancels. Invalid keys stay out of text fields.");
                    egui::ScrollArea::horizontal().max_width((ui.available_width()-34.0).max(40.0)).auto_shrink([false,true]).show(ui,|ui| {ui.horizontal(|ui| {
                        for hint in hints {
                            let reason=hint.command.and_then(|command|self.command_unavailable(command));
                            let response=ui.add_enabled(reason.is_none(),egui::Button::new(format!("{}  {}",hint.key,hint.label)).small());
                            if response.clicked() {choice=Some(hint.key);}
                            if let Some(reason)=reason {response.on_hover_text(reason);}
                        }
                    });});
                    cancel=Icon::Close.button(ui,"Cancel · Esc").clicked();
                });
            });
        });
        self.keys.hint_rect = Some(response.response.rect);
        if cancel {
            self.dismiss_keyboard_surface(ctx);
        } else if let Some(key) = choice
            && let Some(command) = self.keys.leader.feed(key)
        {
            self.run_command(command, ctx);
        }
    }

    pub(super) fn keyboard_mode(&self, ctx: &egui::Context) -> &'static str {
        if self.remote.capture {
            "REMOTE"
        } else if self.keys.enter_remote.is_some() {
            "WAIT"
        } else if self.keys.leader.prefix.is_some() || self.keys.palette.is_some() {
            "COMMAND"
        } else if self.keys.insert_mode || text_focus(ctx).is_some() {
            "INSERT"
        } else {
            "NORMAL"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (App, egui::Context, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store {
            path: directory.path().join("connections.json"),
        };
        let profiles = ["Alpha", "Beta", "Gamma"].map(|name| Profile {
            name: name.into(),
            address: format!("{}.example", name.to_lowercase()),
            username: "alice".into(),
            remember_password: false,
            ..Profile::default()
        });
        store
            .save(&Settings {
                connections: profiles.into(),
                ..Settings::default()
            })
            .unwrap();
        let ctx = egui::Context::default();
        let mut app = App::load(&ctx, Ok(store));
        app.contact_drawer = true;
        frame(&mut app, &ctx, Vec::new());
        (app, ctx, directory)
    }
    fn frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 700.0),
                )),
                events,
                focused: true,
                ..Default::default()
            },
            |ctx| app.ui(ctx),
        );
    }
    fn key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
        [true, false]
            .into_iter()
            .map(|pressed| egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            })
            .collect()
    }
    fn press(app: &mut App, ctx: &egui::Context, value: egui::Key) {
        frame(app, ctx, key(value, egui::Modifiers::NONE));
    }
    fn chord(app: &mut App, ctx: &egui::Context, keys: &[egui::Key]) {
        for value in keys {
            press(app, ctx, *value);
        }
    }

    #[test]
    fn normal_contact_motions_search_and_enter_use_the_selected_contact() {
        let (mut app, ctx, _) = fixture();
        assert_eq!(app.draft.name, "Alpha");
        press(&mut app, &ctx, egui::Key::J);
        assert_eq!(app.draft.name, "Beta");
        frame(&mut app, &ctx, key(egui::Key::G, egui::Modifiers::SHIFT));
        assert_eq!(app.draft.name, "Gamma");
        chord(&mut app, &ctx, &[egui::Key::G, egui::Key::G]);
        assert_eq!(app.draft.name, "Alpha");
        press(&mut app, &ctx, egui::Key::Slash);
        frame(&mut app, &ctx, vec![egui::Event::Text("Beta".into())]);
        press(&mut app, &ctx, egui::Key::Enter);
        assert_eq!(app.draft.name, "Beta");
        assert!(app.remote.session.is_none());
        assert_eq!(app.notice.as_deref(), Some("Enter a password."));
        assert_eq!(
            ctx.memory(|memory| memory.focused()),
            Some(egui::Id::new("connection_password"))
        );
    }
    #[test]
    fn literal_spaces_colons_and_question_marks_stay_in_text_fields() {
        let (mut app, ctx, _) = fixture();
        let id = egui::Id::new(("contact_field", "Name"));
        ctx.memory_mut(|memory| memory.request_focus(id));
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text(" typed : / ? j k ".into())],
        );
        assert!(app.draft.name.contains("typed : / ? j k"));
        assert!(app.keys.leader.prefix.is_none() && app.keys.palette.is_none() && !app.keys.help);
        press(&mut app, &ctx, egui::Key::Escape);
        assert_eq!(app.keyboard_mode(&ctx), "NORMAL");
        press(&mut app, &ctx, egui::Key::I);
        assert_eq!(ctx.memory(|memory| memory.focused()), Some(id));
    }
    #[test]
    fn insert_mode_keeps_native_tab_and_checkbox_space_until_escape() {
        let (mut app, ctx, _) = fixture();
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("connection_password")));
        frame(&mut app, &ctx, vec![egui::Event::Text("fixture".into())]);
        press(&mut app, &ctx, egui::Key::Tab);
        frame(&mut app, &ctx, Vec::new());
        press(&mut app, &ctx, egui::Key::Space);
        assert!(app.draft.remember_password);
        assert!(app.keys.leader.prefix.is_none());
        press(&mut app, &ctx, egui::Key::Escape);
        assert!(!app.keys.insert_mode);
        press(&mut app, &ctx, egui::Key::Space);
        assert_eq!(app.keys.leader.prefix.as_deref(), Some(""));
    }

    #[test]
    fn control_k_from_password_owns_invalid_and_pasted_input_then_restores_focus() {
        let (mut app, ctx, _) = fixture();
        let id = egui::Id::new("connection_password");
        ctx.memory_mut(|memory| memory.request_focus(id));
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("fixture-secret".into())],
        );
        frame(&mut app, &ctx, key(egui::Key::K, egui::Modifiers::CTRL));
        assert_eq!(app.keys.leader.prefix.as_deref(), Some(""));
        chord(&mut app, &ctx, &[egui::Key::C, egui::Key::Z]);
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Paste("discarded-secret".into()),
                egui::Event::Text("discarded".into()),
            ],
        );
        assert!(app.keys.leader.invalid);
        assert_eq!(app.keys.leader.prefix.as_deref(), Some("c"));
        assert_eq!(app.password.as_str(), "fixture-secret");
        press(&mut app, &ctx, egui::Key::Backspace);
        assert_eq!(app.keys.leader.prefix.as_deref(), Some(""));
        press(&mut app, &ctx, egui::Key::Escape);
        assert_eq!(ctx.memory(|memory| memory.focused()), Some(id));
        assert_eq!(app.password.as_str(), "fixture-secret");
        press(&mut app, &ctx, egui::Key::Escape);
        press(&mut app, &ctx, egui::Key::Escape);
        assert!(!app.drawer_open());
        assert!(app.password.is_empty());
    }
    #[test]
    fn leader_rechecks_availability_and_delete_only_opens_confirmation() {
        let (mut app, ctx, _) = fixture();
        chord(&mut app, &ctx, &[egui::Key::Space, egui::Key::C]);
        app.remote.active_profile = Some(app.draft.clone());
        press(&mut app, &ctx, egui::Key::X);
        assert!(app.delete_id.is_none());
        assert!(app.notice.as_deref().unwrap().contains("Close"));
        app.disconnect();
        chord(
            &mut app,
            &ctx,
            &[egui::Key::Space, egui::Key::C, egui::Key::X],
        );
        assert_eq!(app.delete_id, Some(app.draft.id));
        assert!(app.pending_delete.is_none());
        press(&mut app, &ctx, egui::Key::Escape);
        assert!(app.delete_id.is_none());
        assert_eq!(app.settings.connections.len(), 3);
    }
    #[test]
    fn palette_and_leader_share_favorite_action_and_search_cancel_restores_selection() {
        let (mut app, ctx, _) = fixture();
        press(&mut app, &ctx, egui::Key::Colon);
        frame(&mut app, &ctx, vec![egui::Event::Text("favorite".into())]);
        press(&mut app, &ctx, egui::Key::Enter);
        assert!(app.draft.favorite);
        assert!(app.keys.palette.is_none());
        chord(
            &mut app,
            &ctx,
            &[egui::Key::Space, egui::Key::C, egui::Key::F],
        );
        assert!(!app.draft.favorite);
        let original = app.draft.id;
        press(&mut app, &ctx, egui::Key::Slash);
        frame(&mut app, &ctx, vec![egui::Event::Text("Gamma".into())]);
        press(&mut app, &ctx, egui::Key::ArrowDown);
        assert_eq!(app.draft.name, "Gamma");
        press(&mut app, &ctx, egui::Key::Escape);
        assert_eq!(app.draft.id, original);
        assert!(app.search.is_empty());
    }
    #[tokio::test(flavor = "current_thread")]
    async fn captured_tab_enter_and_leader_keys_reach_the_server_without_local_actions() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        tokio::task::LocalSet::new()
            .run_until(async {
                let (mut app, ctx, _directory) = fixture();
                let inputs = Arc::new(AtomicUsize::new(0));
                let (mut server, _identity, certificate) =
                    crate::session::tests::server(true, inputs.clone());
                let handle = server.handle().clone();
                let task = tokio::task::spawn_local(async move { server.run().await });
                let address = tokio::time::timeout(Duration::from_secs(3), handle.local_addr())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
                struct SavedVault;
                impl crate::credentials::Vault for SavedVault {
                    fn load(&self, _: &Profile) -> Result<Option<Zeroizing<String>>, String> {
                        Ok(Some(Zeroizing::new("test-password".into())))
                    }
                    fn save(&self, _: &Profile, _: &str) -> Result<(), String> {
                        Ok(())
                    }
                    fn forget(&self, _: &Profile) -> Result<(), String> {
                        Ok(())
                    }
                }
                let profile = Profile {
                    address: address.to_string(),
                    username: "alice".into(),
                    width: 640,
                    height: 480,
                    remember_password: true,
                    ..app.draft.clone()
                };
                app.credentials = CredentialWorker::with_vault(ctx.clone(), Box::new(SavedVault));
                app.settings.connections[0] = profile.clone();
                app.settings.certificates.insert(
                    profile.validate().unwrap().key(),
                    crate::tls::fingerprint(&certificate),
                );
                app.select_contact(profile);
                app.run_command(Command::Connect, &ctx);
                assert!(app.keys.enter_remote.is_some());
                frame(
                    &mut app,
                    &ctx,
                    vec![egui::Event::Key {
                        key: egui::Key::Colon,
                        physical_key: Some(egui::Key::Semicolon),
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::SHIFT,
                    }],
                );
                tokio::time::timeout(Duration::from_secs(10), async {
                    loop {
                        app.poll(&ctx);
                        if app.remote.connected && app.remote.texture.is_some() {
                            break;
                        }
                        assert!(app.remote.notice.is_none(), "{:?}", app.remote.notice);
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .unwrap();
                frame(&mut app, &ctx, Vec::new());
                assert!(
                    !app.remote.capture,
                    "entry must wait for the held command key"
                );
                frame(
                    &mut app,
                    &ctx,
                    vec![egui::Event::Key {
                        key: egui::Key::Semicolon,
                        physical_key: Some(egui::Key::Semicolon),
                        pressed: false,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
                assert!(
                    ctx.input(|input| input.keys_down.contains(&egui::Key::Colon)),
                    "fixture must preserve the stale logical key"
                );
                assert!(app.remote.capture);
                let sidebar = app.sidebar_visible;
                for (value, modifiers) in [
                    (egui::Key::Tab, egui::Modifiers::NONE),
                    (egui::Key::Enter, egui::Modifiers::NONE),
                    (egui::Key::Space, egui::Modifiers::NONE),
                    (egui::Key::K, egui::Modifiers::CTRL),
                    (egui::Key::Colon, egui::Modifiers::NONE),
                ] {
                    frame(&mut app, &ctx, key(value, modifiers));
                    assert!(app.remote.capture && app.remote.session.is_some());
                    assert!(
                        app.keys.leader.prefix.is_none()
                            && app.keys.palette.is_none()
                            && !app.keys.help
                    );
                    assert_eq!(app.sidebar_visible, sidebar);
                }
                tokio::time::timeout(Duration::from_secs(3), async {
                    while inputs.load(Ordering::Relaxed) == 0 {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .unwrap();
                press(&mut app, &ctx, egui::Key::F8);
                assert!(!app.remote.capture);
                app.run_command(Command::DisplaySettings, &ctx);
                frame(&mut app, &ctx, Vec::new());
                assert!(app.keys.display && app.drawer_rect.is_some());
                assert!(!app.modal_open() && !app.remote.capture);
                assert!(app.remote.connected && app.remote.texture.is_some());
                press(&mut app, &ctx, egui::Key::Escape);
                assert!(!app.drawer_open() && !app.remote.capture);
                assert!(app.remote.connected && app.remote.session.is_some());
                app.run_command(Command::EnterRemote, &ctx);
                frame(&mut app, &ctx, Vec::new());
                assert!(app.remote.capture);
                press(&mut app, &ctx, egui::Key::F8);
                press(&mut app, &ctx, egui::Key::Space);
                assert_eq!(app.keys.leader.prefix.as_deref(), Some(""));
                app.disconnect();
                task.abort();
                let _ = task.await;
            })
            .await;
    }

    #[test]
    fn shifted_punctuation_can_open_the_palette_repeatedly() {
        let (mut app, ctx, _) = fixture();
        for _ in 0..2 {
            frame(
                &mut app,
                &ctx,
                vec![
                    egui::Event::Key {
                        key: egui::Key::Colon,
                        physical_key: Some(egui::Key::Semicolon),
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::SHIFT,
                    },
                    egui::Event::Key {
                        key: egui::Key::Semicolon,
                        physical_key: Some(egui::Key::Semicolon),
                        pressed: false,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            assert!(app.keys.palette.is_some());
            press(&mut app, &ctx, egui::Key::Escape);
        }
    }

    #[test]
    fn interrupted_remote_frame_cannot_execute_a_local_command() {
        let (mut app, ctx, _) = fixture();
        app.keys.interrupted_frame = true;
        let mut events = key(egui::Key::Space, egui::Modifiers::NONE);
        events.extend(key(egui::Key::C, egui::Modifiers::NONE));
        events.extend(key(egui::Key::F, egui::Modifiers::NONE));
        let _ = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| app.keyboard_input(ctx),
        );
        assert!(!app.draft.favorite && app.keys.leader.prefix.is_none());
        assert!(app.keys.inhibit_remote);
        app.keys.enter_remote = Some(app.draft.id);
        app.keys.interrupted_frame = true;
        let _ = ctx.run(
            egui::RawInput {
                events: key(egui::Key::F8, egui::Modifiers::NONE),
                ..Default::default()
            },
            |ctx| app.keyboard_input(ctx),
        );
        assert!(
            app.keys.enter_remote.is_none(),
            "F8 must win over an asynchronous interruption"
        );
    }

    #[test]
    fn pending_capture_blocks_early_commands_and_f8_cancels_the_wait() {
        let (mut app, ctx, _) = fixture();
        app.keys.enter_remote = Some(app.draft.id);
        let mut events = key(egui::Key::Space, egui::Modifiers::NONE);
        events.extend(key(egui::Key::C, egui::Modifiers::NONE));
        events.extend(key(egui::Key::F, egui::Modifiers::NONE));
        let _ = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                app.keyboard_input(ctx);
                assert!(ctx.input(|input| input.events.iter().all(|event| !keyboard_event(event))));
            },
        );
        assert!(!app.draft.favorite);
        assert!(app.keys.leader.prefix.is_none());
        assert_eq!(app.keyboard_mode(&ctx), "WAIT");
        let _ = ctx.run(
            egui::RawInput {
                events: key(egui::Key::F8, egui::Modifiers::NONE),
                ..Default::default()
            },
            |ctx| app.keyboard_input(ctx),
        );
        assert!(app.keys.enter_remote.is_none());
        assert_eq!(app.keyboard_mode(&ctx), "NORMAL");
    }

    #[test]
    fn remote_capture_passes_local_command_keys_and_f8_quarantines_the_release_frame() {
        let (mut app, ctx, _) = fixture();
        app.remote.capture = true;
        app.remote.connected = true;
        app.remote.active_profile = Some(app.draft.clone());
        let mut events = key(egui::Key::Space, egui::Modifiers::NONE);
        events.extend(key(egui::Key::K, egui::Modifiers::CTRL));
        events.push(egui::Event::Text(":j?".into()));
        let count = events.len();
        let _ = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                app.keyboard_input(ctx);
                assert!(ctx.input(|input| input.events.iter().all(|event| !keyboard_event(event))));
                let owned = app.keys.remote_input.as_ref().unwrap();
                assert_eq!(owned.id, app.draft.id);
                assert_eq!(owned.events.len(), count);
            },
        );
        assert!(app.keys.leader.prefix.is_none() && app.keys.palette.is_none());
        let mut events = key(egui::Key::F8, egui::Modifiers::NONE);
        events.extend(key(egui::Key::Space, egui::Modifiers::NONE));
        events.push(egui::Event::Text(":j?".into()));
        let _ = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                app.keyboard_input(ctx);
                assert!(ctx.input(|input| input.events.iter().all(|event| !keyboard_event(event))));
            },
        );
        assert!(!app.remote.capture && app.keys.inhibit_remote);
        assert!(app.keys.leader.prefix.is_none());
    }
}
