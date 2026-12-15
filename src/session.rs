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
use crate::tls::fingerprint;

#[cfg(test)]
mod tests;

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
    Closed(String),
}

pub struct Frame {
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
}

pub struct Session {
    pub events: mpsc::Receiver<Event>,
    pub frame: Arc<Mutex<Option<Frame>>>,
    input: async_mpsc::Sender<Command>,
    cancel: watch::Sender<bool>,
    cancelled: Arc<AtomicBool>,
}

enum Command {
    Input(Vec<FastPathInputEvent>),
    Resize([u16; 2]),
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
        let output = Output {
            events,
            frame: Arc::clone(&frame),
            ctx,
        };
        let callback_cancelled = Arc::clone(&cancelled);
        std::thread::Builder::new().name("rdper-session".into()).spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread().enable_all().build()
                .map_err(anyhow::Error::from)
                .and_then(|runtime| runtime.block_on(async {
                    tokio::select! {
                        biased;
                        _ = cancellation.changed() => Ok(()),
                        result = run(profile, password, endpoint, pinned, callback_cancelled, input_receiver, &output) => result,
                    }
                }));
            output.send(Event::Closed(match result {
                Ok(()) => "Session ended.".into(),
                Err(error) => format!("{error:#}"),
            }));
        }).context("Could not start the connection worker.")?;
        Ok(Self {
            events: receiver,
            frame,
            input,
            cancel,
            cancelled,
        })
    }

    pub fn send(&self, events: Vec<FastPathInputEvent>) -> Result<()> {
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
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        let _ = self.cancel.send(true);
    }
}

struct Output {
    events: mpsc::SyncSender<Event>,
    frame: Arc<Mutex<Option<Frame>>>,
    ctx: egui::Context,
}

impl Output {
    fn send(&self, event: Event) {
        let _ = self.events.try_send(event);
        self.ctx.request_repaint();
    }

    fn image(&self, image: &DecodedImage) {
        if let Ok(mut latest) = self.frame.lock() {
            *latest = Some(Frame {
                width: image.width(),
                height: image.height(),
                rgba: image.data().to_vec(),
            });
        }
        self.ctx.request_repaint();
    }
}

async fn run(
    profile: Profile,
    password: Zeroizing<String>,
    endpoint: Endpoint,
    pinned: Option<String>,
    cancelled: Arc<AtomicBool>,
    mut inputs: async_mpsc::Receiver<Command>,
    output: &Output,
) -> Result<()> {
    output.send(Event::Status("Connecting to server…"));
    let tcp = timeout(
        Duration::from_secs(15),
        TcpStream::connect((endpoint.host.as_str(), endpoint.port)),
    )
    .await
    .context("The server did not respond within 15 seconds.")?
    .context("Could not reach the server. Check the address, port, and network.")?;
    tcp.set_nodelay(true)?;
    let mut connector =
        connector::ClientConnector::new(build_config(&profile, password), tcp.local_addr()?)
            .with_static_channel(
                ironrdp::dvc::DrdynvcClient::new()
                    .with_max_transport_message_size(1024 * 1024)
                    .with_dynamic_channel(crate::display_channel::BoundedDisplay::new()),
            );
    connector.static_channels.set_max_message_size(1024 * 1024);
    let mut framed = TokioFramed::new(tcp);
    let upgrade = timeout(
        Duration::from_secs(20),
        ironrdp_tokio::connect_begin(&mut framed, &mut connector),
    )
    .await
    .context("RDP negotiation timed out.")??;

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
    let tls_config = crate::tls::client_config(pinned, callback)?;
    let server_name = tokio_rustls::rustls::pki_types::ServerName::try_from(endpoint.host.clone())?;
    let tls = timeout(
        Duration::from_secs(140),
        tokio_rustls::TlsConnector::from(Arc::new(tls_config))
            .connect(server_name, framed.into_inner_no_leftover()),
    )
    .await
    .context("TLS handshake timed out.")?
    .context("The server's TLS connection could not be verified.")?;
    use x509_cert::der::Decode as _;
    let cert = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|chain| chain.first())
        .context("The server certificate is missing.")?;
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
    .context("Sign-in timed out.")??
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
    output.send(Event::Connected);
    output.image(&image);
    let mut dirty = false;
    let mut resize_ready = false;
    let mut resize_broken = false;
    let mut pending_resize: Option<([u16; 2], Instant)> = None;
    let mut resizing: Option<Instant> = None;
    let mut repaint = tokio::time::interval(Duration::from_millis(33));
    repaint.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let outputs = tokio::select! {
            input = inputs.recv() => match input {
                Some(Command::Input(input)) => stage.process_fastpath_input(&mut image, &input)?,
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
                None => return Ok(()),
            },
            pdu = framed.read_pdu() => {
                let (action, payload) = pdu.context("The remote connection was lost.")?;
                stage.process(&mut image, action, &payload, framed.last_read_at())?
            },
            _ = repaint.tick(), if dirty || pending_resize.is_some() || resizing.is_some() => {
                if dirty { output.image(&image); dirty = false; }
                Vec::new()
            },
        };
        for item in outputs {
            match item {
                ActiveStageOutput::ResponseFrame(bytes) => {
                    timeout(Duration::from_secs(15), framed.write_all(&bytes))
                        .await
                        .context("The server stopped reading data.")??;
                }
                ActiveStageOutput::GraphicsUpdate(_) => dirty = true,
                ActiveStageOutput::Terminate(reason) => {
                    bail!("The server ended the session: {reason:?}")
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
                    dirty = true;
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
        keyboard_layout: 0x0409,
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
        enable_server_pointer: false,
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
        desktop_scale_factor: 0,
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
