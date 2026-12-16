//! Protocol checks use an in-process server with synthetic pixels and input.
//! No display server, desktop session, clipboard, or host input is accessed.
use std::{
    num::{NonZeroU16, NonZeroUsize},
    sync::atomic::AtomicUsize,
};

use ironrdp::input::{Database, Operation};
use ironrdp_server::{
    BitmapUpdate, Credentials, DesktopSize, DisplayContext, DisplayUpdate, KeyboardEvent,
    MouseEvent, PixelFormat as ServerPixelFormat, RdpServer, RdpServerDisplay,
    RdpServerDisplayUpdates, RdpServerInputHandler, ServerResult,
};

use super::*;

struct Display {
    size: Arc<Mutex<DesktopSize>>,
    changes: tokio::sync::broadcast::Sender<DesktopSize>,
}
struct Updates {
    changes: tokio::sync::broadcast::Receiver<DesktopSize>,
    pointer_sent: bool,
}

#[async_trait::async_trait]
impl RdpServerDisplay for Display {
    async fn size(&mut self) -> DesktopSize {
        *self.size.lock().unwrap()
    }
    async fn updates(
        &mut self,
        _: DisplayContext,
    ) -> ServerResult<Box<dyn RdpServerDisplayUpdates>> {
        Ok(Box::new(Updates {
            changes: self.changes.subscribe(),
            pointer_sent: false,
        }))
    }
    fn request_layout(
        &mut self,
        layout: ironrdp::displaycontrol::pdu::DisplayControlMonitorLayout,
    ) {
        let (width, height) = layout.monitors()[0].dimensions();
        let size = DesktopSize {
            width: width as u16,
            height: height as u16,
        };
        *self.size.lock().unwrap() = size;
        let _ = self.changes.send(size);
    }
}

#[async_trait::async_trait]
impl RdpServerDisplayUpdates for Updates {
    async fn next_update(&mut self) -> ServerResult<Option<DisplayUpdate>> {
        if !self.pointer_sent {
            self.pointer_sent = true;
            return Ok(Some(DisplayUpdate::RGBAPointer(
                ironrdp_server::RGBAPointer {
                    cache_index: 0,
                    width: 2,
                    height: 2,
                    hot_x: 1,
                    hot_y: 1,
                    data: [255, 255, 255, 255].repeat(4),
                },
            )));
        }
        tokio::select! {
            Ok(size) = self.changes.recv() => return Ok(Some(DisplayUpdate::Resize(size))),
            _ = tokio::time::sleep(Duration::from_millis(30)) => {},
        }
        Ok(Some(DisplayUpdate::Bitmap(BitmapUpdate {
            x: 0,
            y: 0,
            width: NonZeroU16::new(32).unwrap(),
            height: NonZeroU16::new(32).unwrap(),
            format: ServerPixelFormat::BgrA32,
            data: [30, 80, 140, 255].repeat(32 * 32).into(),
            stride: NonZeroUsize::new(32 * 4).unwrap(),
        })))
    }
}

struct InputHandler(Arc<AtomicUsize>);

impl RdpServerInputHandler for InputHandler {
    fn keyboard(&mut self, _: KeyboardEvent) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    fn mouse(&mut self, _: MouseEvent) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) fn server(
    nla: bool,
    inputs: Arc<AtomicUsize>,
) -> (RdpServer, tempfile::TempDir, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let rcgen::CertifiedKey { cert, key_pair } =
        rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    use tokio_rustls::rustls::{
        self,
        pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer},
    };
    use x509_cert::der::Decode as _;
    let parsed = x509_cert::Certificate::from_der(cert.der().as_ref()).unwrap();
    let public_key = parsed
        .tbs_certificate()
        .subject_public_key_info()
        .subject_public_key
        .as_bytes()
        .unwrap()
        .to_vec();
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.der().clone()],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_pair.serialize_der())),
    )
    .unwrap();
    // Keep the fixture from exporting server keys while testing client logging policy.
    config.key_log = Arc::new(rustls::NoKeyLog);
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let builder = RdpServer::builder().with_addr(([127, 0, 0, 1], 0));
    let builder = if nla {
        builder.with_hybrid(acceptor, public_key)
    } else {
        builder.with_tls(acceptor)
    };
    let mut server = builder
        .with_input_handler(InputHandler(inputs))
        .with_display_handler(Display {
            size: Arc::new(Mutex::new(DesktopSize {
                width: 640,
                height: 480,
            })),
            changes: tokio::sync::broadcast::channel(4).0,
        })
        .build();
    server.set_credentials(Some(Credentials {
        username: "alice".into(),
        password: "test-password".into(),
        domain: None,
    }));
    (server, dir, cert.der().to_vec())
}

async fn next_event(events: &mpsc::Receiver<Event>) -> Event {
    timeout(Duration::from_secs(10), async {
        loop {
            match events.try_recv() {
                Ok(event) => return event,
                Err(mpsc::TryRecvError::Empty) => {
                    tokio::time::sleep(Duration::from_millis(5)).await
                }
                Err(error) => panic!("worker stopped without a completion event: {error}"),
            }
        }
    })
    .await
    .expect("session event deadline")
}

#[tokio::test(flavor = "current_thread")]
async fn nla_required_never_downgrades_to_a_tls_only_server() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (mut server, _identity, _) = server(false, Arc::new(AtomicUsize::new(0)));
            let handle = server.handle().clone();
            let task = tokio::task::spawn_local(async move { server.run().await });
            let address = timeout(Duration::from_secs(3), handle.local_addr())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let session = Session::start(
                Profile {
                    address: address.to_string(),
                    username: "alice".into(),
                    security: Security::Nla,
                    ..Profile::default()
                },
                Zeroizing::new("test-password".into()),
                None,
                egui::Context::default(),
            )
            .unwrap();
            loop {
                match next_event(&session.events).await {
                    Event::Closed(_) => break,
                    Event::Certificate(_) | Event::Connected => {
                        panic!("NLA-only client accepted TLS-only negotiation")
                    }
                    _ => {}
                }
            }
            task.abort();
            let _ = task.await;
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn dropped_transport_reconnects_with_same_identity_and_can_be_cancelled() {
    tokio::task::LocalSet::new().run_until(async {
        let inputs=Arc::new(AtomicUsize::new(0));
        let (mut server,_identity,certificate)=server(true,inputs.clone());
        let handle=server.handle().clone();
        let task=tokio::task::spawn_local(async move{server.run().await});
        let upstream=timeout(Duration::from_secs(3),handle.local_addr()).await.unwrap().unwrap().unwrap();
        let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address=listener.local_addr().unwrap();
        let (drop_tx,mut drop_rx)=async_mpsc::channel(2);
        let accepts=Arc::new(AtomicUsize::new(0));let seen=accepts.clone();
        let relay=tokio::task::spawn_local(async move {
            loop {
                let (mut downstream,_)=listener.accept().await.unwrap();
                let mut upstream=TcpStream::connect(upstream).await.unwrap();
                seen.fetch_add(1,Ordering::Relaxed);
                tokio::select! {_=tokio::io::copy_bidirectional(&mut downstream,&mut upstream)=>{},_=drop_rx.recv()=>{}}
            }
        });
        let session=Session::start(Profile{address:address.to_string(),username:"alice".into(),width:640,height:480,..Profile::default()},Zeroizing::new("test-password".into()),Some(fingerprint(&certificate)),egui::Context::default()).unwrap();
        for cycle in 0..2 {
            loop {match next_event(&session.events).await {Event::Connected=>break,Event::Closed(reason)=>panic!("reconnect failed: {reason}"),Event::Certificate(_)=>panic!("unchanged identity prompted again"),_=>{}}}
            assert_eq!(accepts.load(Ordering::Relaxed),cycle+1);
            assert_eq!(inputs.load(Ordering::Relaxed),0,"old input replayed into replacement session");
            drop_tx.send(()).await.unwrap();
            loop {match next_event(&session.events).await {Event::Reconnecting{attempt,delay}=>{assert_eq!(attempt,cycle as u8+1);assert_eq!(delay,1<<cycle);break;},Event::Closed(reason)=>panic!("network loss not retried: {reason}"),_=>{}}}
            session.send(vec![FastPathInputEvent::UnicodeKeyboardEvent(ironrdp::pdu::input::fast_path::KeyboardFlags::empty(),120)]).unwrap();
        }
        session.cancel.send(true).unwrap();
        loop {if matches!(next_event(&session.events).await,Event::Closed(_)) {break;}}
        drop(session);
        assert_eq!(accepts.load(Ordering::Relaxed),2);
        relay.abort();task.abort();let _=relay.await;let _=task.await;
    }).await;
}

#[tokio::test(flavor = "current_thread")]
async fn tls_and_nla_connections_render_pixels_and_deliver_input() {
    tokio::task::LocalSet::new()
        .run_until(async {
            for (nla, remembered) in [(false, false), (true, false), (false, true)] {
                let inputs = Arc::new(AtomicUsize::new(0));
                let (mut server, _identity, certificate) = server(nla, inputs.clone());
                let handle = server.handle().clone();
                let task = tokio::task::spawn_local(async move { server.run().await });
                let address = timeout(Duration::from_secs(3), handle.local_addr())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
                let session = Session::start(
                    Profile {
                        address: address.to_string(),
                        username: "alice".into(),
                        width: 640,
                        height: 480,
                        security: if nla { Security::Nla } else { Security::Tls },
                        ..Profile::default()
                    },
                    Zeroizing::new("test-password".into()),
                    remembered.then(|| fingerprint(&certificate)),
                    egui::Context::default(),
                )
                .unwrap();
                let mut approved = false;
                loop {
                    match next_event(&session.events).await {
                        Event::Certificate(challenge) => {
                            assert!(!approved, "certificate was requested more than once");
                            assert!(
                                !remembered,
                                "remembered certificate should not prompt again"
                            );
                            assert_eq!(challenge.endpoint, address.to_string());
                            assert_eq!(challenge.fingerprint, fingerprint(&certificate));
                            assert!(challenge.previous.is_none());
                            challenge.reply.send(true).unwrap();
                            approved = true;
                        }
                        Event::Connected => {
                            assert!(
                                approved || remembered,
                                "connected without certificate consent"
                            );
                            break;
                        }
                        Event::Closed(reason) => panic!("connection failed (NLA {nla}): {reason}"),
                        Event::Status(_)
                        | Event::ResizeReady(_)
                        | Event::ResizeFailed(_)
                        | Event::Reconnecting { .. }
                        | Event::Clipboard(_) | Event::Notice(_) => {}
                    }
                }
                timeout(Duration::from_secs(5), async {
                    loop {
                        if let Some(frame) = session.frame.lock().unwrap().as_ref()
                            && frame.rgba[..4] == [140, 80, 30, 255]
                        {
                            assert_eq!([frame.width, frame.height], [640, 480]);
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("decoded server pixels");
                // Simulate the GUI consuming updates; the next bitmap must be
                // delivered as a patch, while custom cursor pixels stay separate.
                session.frame.lock().unwrap().take();
                timeout(Duration::from_secs(3),async {
                    loop {
                        let patch=session.frame.lock().unwrap().take();
                        if let Some(frame)=patch && frame.region.width==32 && frame.region.height==32 {
                            assert_eq!(frame.rgba.len(),32*32*4);break;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }).await.expect("incremental framebuffer update");
                assert!(matches!(session.cursor.lock().unwrap().as_ref(),Some(RemoteCursor::Bitmap(pointer)) if pointer.hotspot_x==1 && pointer.width==2));
                let mut keyboard = Database::new();
                session
                    .send(
                        keyboard
                            .apply([
                                Operation::UnicodeKeyPressed('a'),
                                Operation::UnicodeKeyReleased('a'),
                            ])
                            .to_vec(),
                    )
                    .unwrap();
                timeout(Duration::from_secs(3), async {
                    while inputs.load(Ordering::Relaxed) < 2 {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("server received input");
                loop {
                    match next_event(&session.events).await {
                        Event::ResizeReady(true) => break,
                        Event::Closed(reason) => {
                            panic!("closed before resize capability: {reason}")
                        }
                        _ => {}
                    }
                }
                for expected in [[800, 601], [1024, 768]] {
                    session.resize(expected[0] + 1, expected[1]).unwrap();
                    timeout(Duration::from_secs(8), async {
                        loop {
                            if let Some(frame) = session.frame.lock().unwrap().as_ref()
                                && [frame.width, frame.height] == expected
                                && frame.rgba[..4] == [140, 80, 30, 255]
                            {
                                break;
                            }
                            if let Ok(Event::Closed(reason)) = session.events.try_recv() {
                                panic!("closed during live resize: {reason}");
                            }
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                    })
                    .await
                    .expect("live resize and graphics after reactivation");
                }
                session.cancel.send(true).unwrap();
                loop {
                    if matches!(next_event(&session.events).await, Event::Closed(_)) {
                        break;
                    }
                }
                drop(session);
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            }
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn rejected_certificate_prevents_sign_in() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let inputs = Arc::new(AtomicUsize::new(0));
            let (mut server, _identity, _) = server(false, inputs);
            let handle = server.handle().clone();
            let task = tokio::task::spawn_local(async move { server.run().await });
            let address = timeout(Duration::from_secs(3), handle.local_addr())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let session = Session::start(
                Profile {
                    address: address.to_string(),
                    username: "alice".into(),
                    security: Security::Tls,
                    ..Profile::default()
                },
                Zeroizing::new("test-password".into()),
                Some("previous-fingerprint".into()),
                egui::Context::default(),
            )
            .unwrap();
            let mut rejected = false;
            loop {
                match next_event(&session.events).await {
                    Event::Certificate(challenge) => {
                        assert_eq!(challenge.previous.as_deref(), Some("previous-fingerprint"));
                        challenge.reply.send(false).unwrap();
                        rejected = true;
                    }
                    Event::Connected => panic!("connected despite rejecting the certificate"),
                    Event::Closed(_) => {
                        assert!(rejected);
                        break;
                    }
                    Event::Status(_)
                    | Event::ResizeReady(_)
                    | Event::ResizeFailed(_)
                    | Event::Reconnecting { .. }
                    | Event::Clipboard(_)
                    | Event::Notice(_) => {}
                }
            }
            drop(session);
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn dropping_session_cancels_pending_certificate_prompt() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (mut server, _identity, _) = server(false, Arc::new(AtomicUsize::new(0)));
            let handle = server.handle().clone();
            let task = tokio::task::spawn_local(async move { server.run().await });
            let address = timeout(Duration::from_secs(3), handle.local_addr())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let mut session = Session::start(
                Profile {
                    address: address.to_string(),
                    username: "alice".into(),
                    security: Security::Tls,
                    ..Profile::default()
                },
                Zeroizing::new("test-password".into()),
                None,
                egui::Context::default(),
            )
            .unwrap();
            let pending_prompt = loop {
                match next_event(&session.events).await {
                    Event::Certificate(challenge) => break challenge,
                    Event::Status(_)
                    | Event::ResizeReady(_)
                    | Event::ResizeFailed(_)
                    | Event::Reconnecting { .. }
                    | Event::Clipboard(_)
                    | Event::Notice(_) => {}
                    _ => panic!("expected certificate approval before connecting"),
                }
            };
            let events = std::mem::replace(&mut session.events, mpsc::channel().1);
            drop(session);
            assert!(matches!(
                timeout(Duration::from_secs(2), next_event(&events))
                    .await
                    .unwrap(),
                Event::Closed(_)
            ));
            // Keep the prompt alive until after the worker exits; cancellation must
            // not rely on the GUI dropping its reply sender.
            drop(pending_prompt);
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn refused_transport_reports_a_stable_category() {
    // Keep the port reserved without listening; parallel fixtures cannot reuse it.
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let endpoint = Endpoint::parse(&socket.local_addr().unwrap().to_string()).unwrap();
    let error = connect_transport(&endpoint).await.unwrap_err();
    assert_eq!(Failure::from_error(&error), Failure::Refused);
    assert!(error.chain().any(|cause| cause.is::<TransportFailure>()));
}

#[tokio::test(flavor = "current_thread")]
async fn malformed_negotiation_reports_protocol_failure_without_retry() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0; 1024];
        let _ = stream.read(&mut request).await;
        stream.write_all(&[0, 0, 0, 4]).await.unwrap();
    });
    let session = Session::start(
        Profile {
            address: address.to_string(),
            username: "alice".into(),
            ..Profile::default()
        },
        Zeroizing::new("fixture-password".into()),
        None,
        egui::Context::default(),
    )
    .unwrap();
    loop {
        match next_event(&session.events).await {
            Event::Closed(reason) => {
                assert_eq!(reason, Failure::Protocol);
                break;
            }
            Event::Reconnecting { .. } => panic!("malformed protocol was retried"),
            Event::Connected | Event::Certificate(_) => {
                panic!("invalid negotiation advanced to authentication")
            }
            _ => {}
        }
    }
    server.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn cancellation_closes_transport_while_server_stalls_in_negotiation() {
    use tokio::io::AsyncReadExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let session = Session::start(
        Profile {
            address: address.to_string(),
            username: "alice".into(),
            ..Profile::default()
        },
        Zeroizing::new("fixture-password".into()),
        None,
        egui::Context::default(),
    )
    .unwrap();
    let (mut peer, _) = timeout(Duration::from_secs(3), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut request = [0; 1024];
    assert!(
        timeout(Duration::from_secs(3), peer.read(&mut request))
            .await
            .unwrap()
            .unwrap()
            > 0
    );
    // The peer deliberately sends no reply. Cancel must interrupt the pending read.
    drop(session);
    assert_eq!(
        timeout(Duration::from_secs(2), peer.read(&mut request))
            .await
            .unwrap()
            .unwrap(),
        0
    );
}

#[tokio::test(flavor = "current_thread")]
async fn repeated_initial_transport_loss_never_starts_automatic_retries() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    for _ in 0..8 {
        let session = Session::start(
            Profile {
                address: address.to_string(),
                username: "alice".into(),
                auto_reconnect: true,
                ..Profile::default()
            },
            Zeroizing::new("fixture-password".into()),
            None,
            egui::Context::default(),
        )
        .unwrap();
        let (peer, _) = timeout(Duration::from_secs(3), listener.accept())
            .await
            .unwrap()
            .unwrap();
        drop(peer);
        loop {
            match next_event(&session.events).await {
                Event::Closed(_) => break,
                Event::Reconnecting { .. } => panic!("an unestablished connection was retried"),
                _ => {}
            }
        }
        drop(session);
    }
    assert!(
        timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );
}
