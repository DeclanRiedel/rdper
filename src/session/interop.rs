//! Opt-in probes for disposable real servers, separate from synthetic tests.
use super::*;
use std::io::Read;

#[derive(serde::Deserialize)]
struct Lab {
    address: String,
    username: String,
    password: String,
    #[serde(default)]
    domain: String,
    security: Security,
    fingerprint: String,
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "Requires an explicitly provisioned disposable Windows/xrdp server"]
async fn real_server_interoperability() {
    let path = std::env::var_os("RDPER_INTEROP_CONFIG")
        .expect("Set RDPER_INTEROP_CONFIG to disposable lab credentials");
    let mut bytes = Zeroizing::new(Vec::new());
    std::fs::File::open(path)
        .unwrap()
        .take(16 * 1024 + 1)
        .read_to_end(&mut bytes)
        .unwrap();
    assert!(bytes.len() <= 16 * 1024);
    let lab: Lab = serde_json::from_slice(&bytes).expect("Invalid lab configuration");
    assert_eq!(
        lab.fingerprint.len(),
        95,
        "Lab requires a SHA-256 certificate fingerprint"
    );
    let session = Session::start(
        Profile {
            address: lab.address,
            username: lab.username,
            domain: lab.domain,
            security: lab.security,
            width: 640,
            height: 480,
            auto_reconnect: false,
            ..Profile::default()
        },
        Zeroizing::new(lab.password),
        Some(lab.fingerprint),
        egui::Context::default(),
    )
    .unwrap();
    timeout(Duration::from_secs(60), async {
        let mut connected = false;
        loop {
            while let Ok(event) = session.events.try_recv() {
                match event {
                    Event::Connected => connected = true,
                    Event::Certificate(_) => {
                        panic!("Lab certificate did not match configured fingerprint")
                    }
                    Event::Closed(reason) => panic!("Real-server probe failed: {reason}"),
                    _ => {}
                }
            }
            let painted = session.frame.lock().unwrap().take().is_some_and(|frame| {
                frame
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|pixel| pixel[..3] != [0, 0, 0])
            });
            if connected && painted {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Real-server sign-in and graphics deadline");
    drop(session);
}
