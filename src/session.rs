use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use eframe::egui;
use ironrdp::{
    connector::{self, connection_activation::ConnectionActivationState},
    core::WriteBuf,
    graphics::image_processing::PixelFormat,
    pdu::input::fast_path::FastPathInputEvent,
    session::{ActiveStageBuilder, ActiveStageOutput, image::DecodedImage},
};
use ironrdp_tokio::{FramedWrite as _, TokioFramed};
use tokio::{
    net::TcpStream,
    sync::{mpsc as async_mpsc, watch},
    time::timeout,
};
use zeroize::Zeroizing;

use crate::config::{Endpoint, Profile, Security, normalized_size};
use crate::diagnostics::Failure;
pub use crate::framebuffer::Frame;
use crate::tls::fingerprint;
use crate::{
    framebuffer::Region,
    reconnect::{Backoff, TransportFailure},
};

#[cfg(test)]
mod interop;
#[cfg(test)]
pub(crate) mod tests;

pub struct CertificateChallenge {
    pub endpoint: String,
    pub fingerprint: String,
    pub previous: Option<String>,
    pub reason: String,
    pub reply: mpsc::SyncSender<bool>,
}

pub enum Event {
    Status(&'static str),
    Certificate(CertificateChallenge),
    Connected,
    ResizeReady(bool),
    ResizeFailed(&'static str),
    Reconnecting { attempt: u8, delay: u64 },
    Clipboard(Zeroizing<String>),
    Notice(&'static str),
    Closed(Failure),
}

#[derive(Default)]
pub enum RemoteCursor {
    #[default]
    Default,
    Hidden,
    Bitmap(Arc<ironrdp::graphics::pointer::DecodedPointer>),
}

pub struct Session {
    pub events: mpsc::Receiver<Event>,
    pub frame: Arc<Mutex<Option<Frame>>>,
    pub cursor: Arc<Mutex<Option<RemoteCursor>>>,
    input: async_mpsc::Sender<Command>,
    cancel: watch::Sender<bool>,
    cancelled: Arc<AtomicBool>,
    clipboard_focused: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
}

enum Command {
    Input(Vec<FastPathInputEvent>),
    Resize([u16; 2]),
    Paste(Zeroizing<String>),
}

impl Session {
    pub fn start(
        profile: Profile,
        password: Zeroizing<String>,
        pinned: Option<String>,
        ctx: egui::Context,
    ) -> Result<Self> {
        let endpoint = profile.validate()?;
        let (events, receiver) = mpsc::sync_channel(64);
        let (input, input_receiver) = async_mpsc::channel(128);
        let (cancel, mut cancellation) = watch::channel(false);
        let cancelled = Arc::new(AtomicBool::new(false));
        let frame = Arc::new(Mutex::new(None));
        let cursor = Arc::new(Mutex::new(None));
        let clipboard_focused = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let output = Output {
            events,
            frame: Arc::clone(&frame),
            ctx,
            cursor: Arc::clone(&cursor),
            established: Mutex::new(None),
            accepted_pin: Mutex::new(None),
            clipboard_focused: Arc::clone(&clipboard_focused),
            ready: Arc::clone(&ready),
        };
        let callback_cancelled = Arc::clone(&cancelled);
        std::thread::Builder::new().name("rdper-session".into()).spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread().enable_all().build()
                .map_err(|error| anyhow::Error::new(error).context(Failure::Worker))
                .and_then(|runtime| runtime.block_on(async {
                    tokio::select! {
                        biased;
                        _ = cancellation.changed() => Ok(()),
                        result = run_reconnecting(profile, password, endpoint, pinned, callback_cancelled, input_receiver, &output) => result,
                    }
                }));
            output.send(Event::Closed(match result {
                Ok(()) => Failure::Ended,
                Err(error) => Failure::from_error(&error),
            }));
        }).context("Could not start the connection worker.")?;
        Ok(Self {
            events: receiver,
            frame,
            cursor,
            input,
            cancel,
            cancelled,
            clipboard_focused,
            ready,
        })
    }

    pub fn send(&self, events: Vec<FastPathInputEvent>) -> Result<()> {
        if !self.ready.load(Ordering::Relaxed) {
            return Ok(());
        }
        if !events.is_empty() {
            self.input
                .try_send(Command::Input(events))
                .context("The connection cannot keep up with input. Reconnect to continue.")?;
        }
        Ok(())
    }

    pub fn resize(&self, width: u16, height: u16) -> Result<()> {
        self.input
            .try_send(Command::Resize(normalized_size(width, height)))
            .context("Could not queue desktop resize.")?;
        Ok(())
    }

    pub fn clipboard_focus(&self, focused: bool) {
        self.clipboard_focused.store(focused, Ordering::Relaxed);
    }
    pub fn paste(&self, text: String) -> Result<()> {
        ensure!(
            self.ready.load(Ordering::Relaxed),
            "Wait for the connection before pasting."
        );
        ensure!(
            text.len() <= crate::clipboard::TEXT_LIMIT && !text.contains('\0'),
            "Clipboard text must be under 256 KiB and contain no NUL characters."
        );
        self.input
            .try_send(Command::Paste(Zeroizing::new(text)))
            .map_err(|_| anyhow::anyhow!("Could not queue clipboard paste."))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.clipboard_focused.store(false, Ordering::Relaxed);
        let _ = self.cancel.send(true);
    }
}

struct Output {
    events: mpsc::SyncSender<Event>,
    frame: Arc<Mutex<Option<Frame>>>,
    ctx: egui::Context,
    cursor: Arc<Mutex<Option<RemoteCursor>>>,
    established: Mutex<Option<Instant>>,
    accepted_pin: Mutex<Option<String>>,
    clipboard_focused: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
}

impl Output {
    fn send(&self, event: Event) {
        let _ = self.events.try_send(event);
        self.ctx.request_repaint();
    }

    fn image(&self, image: &DecodedImage) {
        self.image_region(image, Region::full(image.width(), image.height()));
    }

    fn image_region(&self, image: &DecodedImage, region: Region) {
        if let Ok(mut latest) = self.frame.lock() {
            *latest = Some(Frame::capture(image, region, latest.as_ref()));
        }
        self.ctx.request_repaint();
    }

    fn cursor(&self, cursor: RemoteCursor) {
        if let Ok(mut latest) = self.cursor.lock() {
            *latest = Some(cursor);
        }
        self.ctx.request_repaint();
    }
}

async fn run_reconnecting(
    profile: Profile,
    password: Zeroizing<String>,
    endpoint: Endpoint,
    mut pinned: Option<String>,
    cancelled: Arc<AtomicBool>,
    mut inputs: async_mpsc::Receiver<Command>,
    output: &Output,
) -> Result<()> {
    let mut backoff = Backoff::default();
    let mut established = false;
    loop {
        *output
            .established
            .lock()
            .map_err(|_| anyhow::anyhow!("Session state unavailable."))? = None;
        let result = run(
            profile.clone(),
            password.clone(),
            Endpoint {
                host: endpoint.host.clone(),
                port: endpoint.port,
            },
            pinned.clone(),
            Arc::clone(&cancelled),
            &mut inputs,
            output,
        )
        .await;
        output.ready.store(false, Ordering::Relaxed);
        let connected_at = *output
            .established
            .lock()
            .map_err(|_| anyhow::anyhow!("Session state unavailable."))?;
        let connected = connected_at.is_some();
        established |= connected;
        let Err(error) = result else {
            return result;
        };
        let stable_for = connected_at.map_or(Duration::ZERO, |at| at.elapsed());
        let Some((attempt, delay)) = profile
            .auto_reconnect
            .then(|| backoff.next(established, stable_for, &error))
            .flatten()
        else {
            return Err(error);
        };
        output.send(Event::Reconnecting {
            attempt,
            delay: delay.as_secs(),
        });
        if let Some(pin) = output.accepted_pin.lock().ok().and_then(|pin| pin.clone()) {
            pinned = Some(pin);
        }
        output.cursor(RemoteCursor::Default);
        while inputs.try_recv().is_ok() {} // Never replay input into a new session.
        tokio::time::sleep(delay).await;
        while inputs.try_recv().is_ok() {}
    }
}

async fn run(
    profile: Profile,
    password: Zeroizing<String>,
    endpoint: Endpoint,
    pinned: Option<String>,
    cancelled: Arc<AtomicBool>,
    inputs: &mut async_mpsc::Receiver<Command>,
    output: &Output,
) -> Result<()> {
    output.send(Event::Status("Connecting to server…"));
    let tcp = connect_transport(&endpoint).await?;
    tcp.set_nodelay(true)?;
    let mut connector =
        connector::ClientConnector::new(build_config(&profile, password), tcp.local_addr()?)
            .with_static_channel(
                ironrdp::dvc::DrdynvcClient::new()
                    .with_max_transport_message_size(1024 * 1024)
                    .with_dynamic_channel(crate::display_channel::BoundedDisplay::new()),
            );
    connector.static_channels.set_max_message_size(1024 * 1024);
    let (clipboard_tx, mut clipboard_rx) = async_mpsc::channel(16);
    if profile.share_clipboard {
        connector = connector.with_static_channel(ironrdp::cliprdr::CliprdrClient::new(Box::new(
            crate::clipboard::Backend::new(clipboard_tx, Arc::clone(&output.clipboard_focused)),
        )));
    }
    let mut framed = TokioFramed::new(tcp);
    let upgrade = timeout(
        Duration::from_secs(20),
        ironrdp_tokio::connect_begin(&mut framed, &mut connector),
    )
    .await
    .context(Failure::Timeout)??;

    output.send(Event::Status("Checking server identity…"));
    let events = output.events.clone();
    let ctx = output.ctx.clone();
    let endpoint_key = endpoint.key();
    let previous_pin = pinned.clone();
    let callback = Arc::new(move |cert: &[u8], reason: &str| {
        let fingerprint = fingerprint(cert);
        let (reply, decision) = mpsc::sync_channel(1);
        if events
            .try_send(Event::Certificate(CertificateChallenge {
                endpoint: endpoint_key.clone(),
                fingerprint,
                previous: previous_pin.clone(),
                reason: reason.to_owned(),
                reply,
            }))
            .is_err()
        {
            return false;
        }
        ctx.request_repaint();
        // The verifier runs on the session worker, never on the GUI thread.
        // Cancellation also interrupts this synchronous certificate callback.
        let deadline = Instant::now() + Duration::from_secs(120);
        while !cancelled.load(Ordering::Relaxed) && Instant::now() < deadline {
            match decision.recv_timeout(Duration::from_millis(100)) {
                Ok(accepted) => return accepted,
                Err(mpsc::RecvTimeoutError::Disconnected) => return false,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        false
    });
    let tls_config = crate::tls::client_config(pinned, callback).context(Failure::Certificate)?;
    let server_name = tokio_rustls::rustls::pki_types::ServerName::try_from(endpoint.host.clone())?;
    let tls = timeout(
        Duration::from_secs(140),
        tokio_rustls::TlsConnector::from(Arc::new(tls_config))
            .connect(server_name, framed.into_inner_no_leftover()),
    )
    .await
    .context(Failure::Timeout)?
    .context(Failure::Certificate)?;
    use x509_cert::der::Decode as _;
    let cert = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|chain| chain.first())
        .context("The server certificate is missing.")?;
    if let Ok(mut pin) = output.accepted_pin.lock() {
        *pin = Some(fingerprint(cert.as_ref()));
    }
    let cert =
        x509_cert::Certificate::from_der(cert.as_ref()).context("Invalid server certificate.")?;
    let public_key = cert
        .tbs_certificate()
        .subject_public_key_info()
        .subject_public_key
        .as_bytes()
        .context("The server certificate contains no public key.")?
        .to_vec();
    let upgraded = ironrdp_tokio::mark_as_upgraded(upgrade, &mut connector);
    let mut framed = TokioFramed::new(tls);
    let mut network = crate::auth_network::AuthNetwork::default();
    output.send(Event::Status("Signing in…"));
    let result = timeout(
        Duration::from_secs(30),
        ironrdp_tokio::connect_finalize(
            upgraded,
            connector,
            &mut framed,
            &mut network,
            endpoint.host.into(),
            public_key,
            None,
        ),
    )
    .await
    .context(Failure::Timeout)??
    .into_connected()
    .context("The server redirected this session. Connect directly to the target server.")?;
    check_input_capabilities(result.input_flags)?;
    let activation_factory = result.activation_factory;
    let mut image = new_image(result.desktop_size.width, result.desktop_size.height)?;
    let mut stage = ActiveStageBuilder {
        static_channels: result.static_channels,
        user_channel_id: result.user_channel_id,
        io_channel_id: result.io_channel_id,
        message_channel_id: result.message_channel_id,
        share_id: result.share_id,
        compression_type: result.compression_type,
        enable_server_pointer: result.enable_server_pointer,
        pointer_software_rendering: result.pointer_software_rendering,
    }
    .build();
    while inputs.try_recv().is_ok() {}
    output.ready.store(true, Ordering::Relaxed);
    output.send(Event::Connected);
    if let Ok(mut established) = output.established.lock() {
        *established = Some(Instant::now());
    }
    output.cursor(RemoteCursor::Default);
    output.image(&image);
    let mut dirty: Option<Region> = None;
    let mut resize_ready = false;
    let mut resize_broken = false;
    let mut pending_resize: Option<([u16; 2], Instant)> = None;
    let mut resizing: Option<Instant> = None;
    let mut clipboard_open = profile.share_clipboard;
    let mut paste_deadline: Option<Instant> = None;
    let mut paste_failed = false;
    let mut shortcuts = crate::input::ShortcutState::default();
    let mut cursor_budget = crate::cursor::Budget::default();
    let mut repaint = tokio::time::interval(Duration::from_millis(33));
    repaint.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let outputs = tokio::select! {
            input = inputs.recv() => match input {
                Some(Command::Input(input)) => {shortcuts.observe(&input);stage.process_fastpath_input(&mut image, &input)?},
                Some(Command::Resize(size)) => {
                    // Servers can ignore a no-op resize without reactivating.
                    // Do not start an acknowledgement timeout for that case.
                    pending_resize = if resizing.is_none() && size == [image.width(), image.height()] {
                        None
                    } else {
                        Some((size, Instant::now()))
                    };
                    Vec::new()
                },
                Some(Command::Paste(text)) => {
                    if paste_failed {output.send(Event::Notice("Clipboard paste timed out. Reconnect to try again."));continue;}
                    if let Some(client)=stage.get_svc_processor_mut::<ironrdp::cliprdr::CliprdrClient>() {
                        if client.is_ready() && client.downcast_backend_mut::<crate::clipboard::Backend>().is_some_and(|backend|backend.offer(text.to_string())) {
                            paste_deadline=Some(Instant::now()+Duration::from_secs(5));
                            let messages=client.initiate_copy(&crate::clipboard::formats())?;
                            vec![ActiveStageOutput::ResponseFrame(stage.process_svc_processor_messages(messages)?) ]
                        } else {output.send(Event::Notice("Clipboard unavailable or previous paste is still pending."));Vec::new()}
                    } else {output.send(Event::Notice("Server clipboard unavailable. Disable sharing to paste as text."));Vec::new()}
                },
                None => return Ok(()),
            },
            pdu = framed.read_pdu() => {
                let (action, payload) = pdu.map_err(|_|TransportFailure("The remote connection was lost."))?;
                stage.process(&mut image, action, &payload, framed.last_read_at())?
            },
            action=clipboard_rx.recv(), if clipboard_open => {
                use crate::clipboard::Action;
                use ironrdp::cliprdr::{CliprdrClient,pdu::ClipboardFormatId};
                match action {
                    Some(Action::PasteReady) if !paste_failed && paste_deadline.is_some_and(|deadline|Instant::now()<deadline) && output.clipboard_focused.load(Ordering::Relaxed) => {
                        paste_deadline=None;
                        let events=shortcuts.paste();
                        stage.process_fastpath_input(&mut image,&events)?
                    },
                    Some(Action::RemoteText(text)) => {if output.clipboard_focused.load(Ordering::Relaxed) {output.send(Event::Clipboard(text));} Vec::new()},
                    Some(Action::PasteRejected)=>{paste_deadline=None;output.send(Event::Notice("Remote clipboard rejected the paste."));Vec::new()},
                    Some(action) => {
                        let client=stage.get_svc_processor_mut::<CliprdrClient>().context("Clipboard channel unavailable.")?;
                        let messages=match action {
                            Action::OfferEmpty=>client.initiate_copy(&[])?,
                            Action::RequestRemote=>client.initiate_paste(ClipboardFormatId::CF_UNICODETEXT)?,
                            Action::SendData(format)=>client.submit_format_data(crate::clipboard::response(client,format))?,
                            _=>continue,
                        };
                        vec![ActiveStageOutput::ResponseFrame(stage.process_svc_processor_messages(messages)?) ]
                    },
                    None=>{clipboard_open=false;Vec::new()},
                }
            },
            _ = repaint.tick(), if dirty.is_some() || pending_resize.is_some() || resizing.is_some() || paste_deadline.is_some() => {
                if let Some(region)=dirty.take() { output.image_region(&image,region); }
                Vec::new()
            },
        };
        if paste_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            paste_deadline = None;
            paste_failed = true;
            output.send(Event::Notice(
                "Clipboard paste timed out. Reconnect to try again.",
            ));
        }
        for item in outputs {
            match item {
                ActiveStageOutput::ResponseFrame(bytes) => {
                    timeout(Duration::from_secs(15), framed.write_all(&bytes))
                        .await
                        .map_err(|_| TransportFailure("The server stopped reading data."))?
                        .map_err(|_| TransportFailure("The remote connection was lost."))?;
                }
                ActiveStageOutput::GraphicsUpdate(rect) => {
                    if let Some(region) = Region::from_rdp(rect, image.width(), image.height()) {
                        dirty = Some(dirty.map_or(region, |previous| previous.union(region)));
                    }
                }
                ActiveStageOutput::PointerDefault => output.cursor(RemoteCursor::Default),
                ActiveStageOutput::PointerHidden => output.cursor(RemoteCursor::Hidden),
                ActiveStageOutput::PointerBitmap(pointer) => {
                    cursor_budget.admit(&pointer)?;
                    output.cursor(RemoteCursor::Bitmap(pointer));
                }
                ActiveStageOutput::Terminate(reason) => {
                    let _ = reason;
                    return Err(Failure::Ended.into());
                }
                ActiveStageOutput::DeactivateAll => {
                    output.send(Event::Status("Updating remote desktop…"));
                    let mut activation = activation_factory.create();
                    let mut buf = WriteBuf::new();
                    timeout(Duration::from_secs(30), async {
                        loop {
                            ironrdp_tokio::single_sequence_step(
                                &mut framed,
                                &mut activation,
                                &mut buf,
                            )
                            .await?;
                            match activation.connection_activation_state() {
                                ConnectionActivationState::Finalized {
                                    desktop_size,
                                    share_id,
                                    input_flags,
                                    enable_server_pointer,
                                    pointer_software_rendering,
                                    static_channel_chunk_size,
                                    ..
                                } => {
                                    check_input_capabilities(input_flags)?;
                                    image = new_image(desktop_size.width, desktop_size.height)?;
                                    ensure!(
                                        stage.reactivate(
                                            activation.io_channel_id(),
                                            activation.user_channel_id(),
                                            share_id,
                                            enable_server_pointer,
                                            pointer_software_rendering,
                                            static_channel_chunk_size,
                                        ),
                                        "Invalid server channel configuration."
                                    );
                                    break Ok::<(), anyhow::Error>(());
                                }
                                ConnectionActivationState::Redirected { .. } => {
                                    bail!("Server redirection is not supported yet.")
                                }
                                _ => {}
                            }
                        }
                    })
                    .await
                    .context("The server did not finish updating the desktop.")??;
                    dirty = Some(Region::full(image.width(), image.height()));
                    resizing = None;
                    output.send(Event::Connected);
                }
                _ => {}
            }
        }
        let ready = crate::display_channel::ready(&stage) && !resize_broken;
        if ready != resize_ready {
            resize_ready = ready;
            output.send(Event::ResizeReady(ready));
        }
        if let Some((size, requested)) = pending_resize {
            if ready && resizing.is_none() {
                if let Some(frame) = crate::display_channel::resize(&mut stage, size) {
                    timeout(Duration::from_secs(15), framed.write_all(&frame?))
                        .await
                        .context("Desktop resize request timed out.")??;
                    pending_resize = None;
                    resizing = Some(Instant::now());
                }
            } else if !ready && requested.elapsed() > Duration::from_secs(3) {
                pending_resize = None;
                output.send(Event::ResizeFailed(
                    "Live resize unavailable on this server. Reconnect to apply resolution.",
                ));
            }
        }
        if resizing.is_some_and(|started| started.elapsed() > Duration::from_secs(10)) {
            resizing = None;
            pending_resize = None;
            resize_broken = true;
            resize_ready = false;
            output.send(Event::ResizeReady(false));
            output.send(Event::ResizeFailed(
                "Server did not apply resolution. Reconnect to apply it.",
            ));
        }
    }
}

/// One deadline covers name lookup and all resolved-address connection attempts.
async fn connect_transport(endpoint: &Endpoint) -> Result<TcpStream> {
    timeout(Duration::from_secs(15), async {
        let addresses: Vec<_> = tokio::net::lookup_host((endpoint.host.as_str(), endpoint.port))
            .await
            .map_err(|_| Failure::Dns.transport())?
            .take(32)
            .collect();
        if addresses.is_empty() {
            return Err(Failure::Dns.transport());
        }
        TcpStream::connect(addresses.as_slice())
            .await
            .map_err(|error| {
                match error.kind() {
                    std::io::ErrorKind::ConnectionRefused => Failure::Refused,
                    std::io::ErrorKind::TimedOut => Failure::Timeout,
                    _ => Failure::Network,
                }
                .transport()
            })
    })
    .await
    .map_err(|_| Failure::Timeout.transport())?
}

fn new_image(width: u16, height: u16) -> Result<DecodedImage> {
    ensure!(
        width > 0
            && height > 0
            && width <= 8192
            && height <= 8192
            && u64::from(width) * u64::from(height) <= 16_777_216,
        "The server requested an unsupported desktop size."
    );
    Ok(DecodedImage::new(PixelFormat::RgbA32, width, height))
}

fn check_input_capabilities(flags: ironrdp::pdu::rdp::capability_sets::InputFlags) -> Result<()> {
    use ironrdp::pdu::rdp::capability_sets::InputFlags;
    ensure!(
        flags.intersects(InputFlags::FASTPATH_INPUT | InputFlags::FASTPATH_INPUT_2),
        "This server does not support fast-path input, which rdper currently requires."
    );
    ensure!(
        flags.contains(InputFlags::UNICODE),
        "This server does not support Unicode keyboard input, which rdper currently requires."
    );
    Ok(())
}

#[expect(
    deprecated,
    reason = "IronRDP Config literals require the deprecated field"
)]
fn build_config(profile: &Profile, password: Zeroizing<String>) -> connector::Config {
    use ironrdp::pdu::{
        gcc::{ConnectionType, KeyboardType, RdpVersion},
        rdp::{
            capability_sets::{MajorPlatformType, RailSupportLevel},
            client_info::{CompressionType, PerformanceFlags, TimezoneInfo},
        },
    };
    connector::Config {
        credentials: connector::Credentials::UsernamePassword {
            username: profile.username.trim().to_owned(),
            password: password.to_string(),
        },
        domain: (!profile.domain.trim().is_empty()).then(|| profile.domain.trim().to_owned()),
        enable_tls: profile.security != Security::Nla,
        enable_credssp: profile.security != Security::Tls,
        enable_standard_rdp_security: false,
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_layout: profile.keyboard_layout.id(),
        keyboard_functional_keys_count: 12,
        connection_type: ConnectionType::Lan,
        ime_file_name: String::new(),
        dig_product_id: String::new(),
        desktop_size: connector::DesktopSize {
            width: profile.width,
            height: profile.height,
        },
        monitor_layout: None,
        bitmap: None,
        client_build: 0,
        client_name: "rdper".into(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".into(),
        platform: if cfg!(windows) {
            MajorPlatformType::WINDOWS
        } else if cfg!(target_os = "macos") {
            MajorPlatformType::MACINTOSH
        } else {
            MajorPlatformType::UNIX
        },
        enable_server_pointer: true,
        request_data: None,
        autologon: true,
        enable_audio_playback: false,
        enable_audio_capture: false,
        audio_playback_mode: None,
        compression_type: Some(CompressionType::Rdp61),
        pointer_software_rendering: false,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: false,
        rdp_version: RdpVersion::V5_PLUS,
        performance_flags: PerformanceFlags::default(),
        desktop_scale_factor: profile.remote_scale,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        hardware_id: None,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: RailSupportLevel::empty(),
    }
}
