//! State owned by one connection. Only the foreground view may capture input or clipboard.
use crate::{
    config::{DisplayMode, Profile},
    diagnostics::Failure,
    input::Input,
    session::{CertificateChallenge, Event, RemoteCursor, Session},
};
use eframe::egui;
use std::time::Instant;

pub(super) struct Desktop {
    pub(super) session: Option<Session>,
    pub(super) session_title: String,
    pub(super) connected: bool,
    pub(super) status: String,
    pub(super) certificate: Option<CertificateChallenge>,
    pub(super) remember_certificate: bool,
    pub(super) texture: Option<egui::TextureHandle>,
    pub(super) desktop_size: [u16; 2],
    pub(super) input: Input,
    pub(super) capture: bool,
    pub(super) active_profile: Option<Profile>,
    pub(super) reveal_active: bool,
    pub(super) resize_ready: bool,
    pub(super) resize_candidate: Option<([u16; 2], Instant)>,
    pub(super) last_resize: Option<[u16; 2]>,
    pub(super) cursor: RemoteCursor,
    pub(super) cursor_texture: Option<egui::TextureHandle>,
    pub(super) notice: Option<String>,
    pub(super) failure: Option<Failure>,
    pub(super) first_connected: bool,
    pub(super) has_connected: bool,
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            session: None,
            session_title: String::new(),
            connected: false,
            status: "Ready to connect".into(),
            certificate: None,
            remember_certificate: false,
            texture: None,
            desktop_size: [1600, 900],
            input: Input::default(),
            capture: false,
            active_profile: None,
            reveal_active: false,
            resize_ready: false,
            resize_candidate: None,
            last_resize: None,
            cursor: RemoteCursor::Default,
            cursor_texture: None,
            notice: None,
            failure: None,
            first_connected: false,
            has_connected: false,
        }
    }
}

impl Desktop {
    pub(super) fn release(&mut self) {
        self.capture = false;
        let events = self.input.release();
        if let Some(session) = &self.session {
            session.clipboard_focus(false);
            if let Err(error) = session.send(events) {
                let _ = error;
                self.notice = Some(Failure::Input.to_string());
                self.failure = Some(Failure::Input);
                self.close();
            }
        }
    }

    fn close(&mut self) {
        self.session = None;
        self.connected = false;
        self.capture = false;
        self.input = Input::default();
        self.certificate = None;
        self.texture = None;
        self.cursor = RemoteCursor::Default;
        self.cursor_texture = None;
        self.resize_ready = false;
        self.resize_candidate = None;
        self.last_resize = None;
    }

    pub(super) fn poll(&mut self, ctx: &egui::Context, foreground: bool) {
        let mut events = Vec::new();
        if let Some(session) = &self.session {
            for _ in 0..64 {
                match session.events.try_recv() {
                    Ok(event) => events.push(event),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        if !events.iter().any(|event| matches!(event, Event::Closed(_))) {
                            events.push(Event::Closed(Failure::Ended));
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
                    if !self.has_connected {
                        self.first_connected = true;
                        self.has_connected = true;
                    }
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
                    if foreground
                        && self.capture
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
                    self.close();
                    self.notice = Some(reason.to_string());
                    self.failure = Some(reason);
                }
            }
        }
        if !foreground {
            return;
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
            let options = if self
                .active_profile
                .as_ref()
                .map(|p| p.display_mode)
                .unwrap_or_default()
                == DisplayMode::Actual
            {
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
}
