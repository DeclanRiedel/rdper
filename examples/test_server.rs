//! Loopback-only synthetic desktop for isolated GUI checks.
use ironrdp_server::{
    BitmapUpdate, Credentials, DesktopSize, DisplayContext, DisplayUpdate, KeyboardEvent,
    MouseEvent, PixelFormat as ServerPixelFormat, RdpServer, RdpServerDisplay,
    RdpServerDisplayUpdates, RdpServerInputHandler, ServerResult,
};
use sha2::{Digest, Sha256};
use std::time::Duration;
use std::{
    num::{NonZeroU16, NonZeroUsize},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
struct Display {
    size: Arc<Mutex<DesktopSize>>,
    changes: tokio::sync::broadcast::Sender<DesktopSize>,
}
struct Updates(tokio::sync::broadcast::Receiver<DesktopSize>);

#[async_trait::async_trait]
impl RdpServerDisplay for Display {
    async fn size(&mut self) -> DesktopSize {
        *self.size.lock().unwrap()
    }
    async fn updates(
        &mut self,
        _: DisplayContext,
    ) -> ServerResult<Box<dyn RdpServerDisplayUpdates>> {
        Ok(Box::new(Updates(self.changes.subscribe())))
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
        tokio::select! {
            Ok(size) = self.0.recv() => return Ok(Some(DisplayUpdate::Resize(size))),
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

fn server(nla: bool, inputs: Arc<AtomicUsize>) -> (RdpServer, tempfile::TempDir, Vec<u8>) {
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

#[tokio::main(flavor = "current_thread")]
async fn main() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (mut server, _identity, certificate) = server(false, Arc::new(AtomicUsize::new(0)));
            let handle = server.handle().clone();
            let task = tokio::task::spawn_local(async move { server.run().await });
            let address = tokio::time::timeout(Duration::from_secs(3), handle.local_addr())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let fingerprint = Sha256::digest(certificate)
                .iter()
                .map(|byte| format!("{byte:02X}"))
                .collect::<Vec<_>>()
                .join(":");
            println!(
                "{}",
                serde_json::json!({"address": address.to_string(), "fingerprint": fingerprint})
            );
            task.await.unwrap().unwrap();
        })
        .await;
}
