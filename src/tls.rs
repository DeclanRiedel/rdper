//! Endpoint-scoped trust decisions, applied even to certificates signed by a CA.
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use tokio_rustls::rustls::{
    self,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{CertificateDer, ServerName, UnixTime},
};

pub type Decision = Arc<dyn Fn(&[u8], &str) -> bool + Send + Sync>;

pub fn fingerprint(cert: &[u8]) -> String {
    Sha256::digest(cert)
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

pub fn client_config(pin: Option<String>, decision: Decision) -> Result<rustls::ClientConfig> {
    let native = rustls_native_certs::load_native_certs();
    let mut roots = rustls::RootCertStore::empty();
    let (added, _) = roots.add_parsable_certificates(native.certs);
    ensure!(
        added > 0,
        "The OS certificate store contains no usable roots."
    );
    config_with_roots(roots, pin, decision)
}

pub fn strict_client_config() -> Result<rustls::ClientConfig> {
    client_config(None, Arc::new(|_, _| false))
}

fn config_with_roots(
    roots: rustls::RootCertStore,
    pin: Option<String>,
    decision: Decision,
) -> Result<rustls::ClientConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(
        Arc::new(roots),
        provider.clone(),
    )
    .build()
    .context("Could not initialize certificate verification.")?;
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(TrustVerifier {
            verifier,
            pin,
            decision,
        }))
        .with_no_client_auth();
    // Never inherit SSLKEYLOGFILE, including when launched from a developer shell.
    config.key_log = Arc::new(rustls::NoKeyLog);
    // Every new connection must re-check the current certificate and its pin.
    config.resumption = rustls::client::Resumption::disabled();
    Ok(config)
}

struct TrustVerifier {
    verifier: Arc<rustls::client::WebPkiServerVerifier>,
    pin: Option<String>,
    decision: Decision,
}

impl std::fmt::Debug for TrustVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TrustVerifier")
    }
}

impl ServerCertVerifier for TrustVerifier {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if let Some(pin) = &self.pin {
            if *pin == fingerprint(cert.as_ref()) {
                return Ok(ServerCertVerified::assertion());
            }
            // A valid CA chain must never silently override remembered server identity.
            return if (self.decision)(
                cert.as_ref(),
                "The server certificate differs from the remembered certificate.",
            ) {
                Ok(ServerCertVerified::assertion())
            } else {
                Err(rustls::Error::General(
                    "Server certificate changed; connection rejected.".into(),
                ))
            };
        }
        match self
            .verifier
            .verify_server_cert(cert, chain, name, ocsp, now)
        {
            Ok(verified) => Ok(verified),
            Err(error) if (self.decision)(cert.as_ref(), &error.to_string()) => {
                Ok(ServerCertVerified::assertion())
            }
            Err(error) => Err(error),
        }
    }

    // Trusting a certificate never bypasses proof that the server owns its key.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.verifier
            .verify_tls12_signature(message, cert, signature)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.verifier
            .verify_tls13_signature(message, cert, signature)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.verifier.supported_verify_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair, KeyUsagePurpose};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn fixture() -> (
        rustls::RootCertStore,
        CertificateDer<'static>,
        CertificateDer<'static>,
    ) {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let ca_key = KeyPair::generate().unwrap();
        let ca = params.self_signed(&ca_key).unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(ca.der().clone()).unwrap();
        let leaf = || {
            CertificateParams::new(vec!["localhost".into()])
                .unwrap()
                .signed_by(&KeyPair::generate().unwrap(), &ca, &ca_key)
                .unwrap()
                .der()
                .clone()
        };
        (roots, leaf(), leaf())
    }

    fn verifier(
        roots: rustls::RootCertStore,
        pin: Option<String>,
        calls: Arc<AtomicUsize>,
        accept: bool,
    ) -> TrustVerifier {
        TrustVerifier {
            verifier: rustls::client::WebPkiServerVerifier::builder_with_provider(
                Arc::new(roots),
                Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
            )
            .build()
            .unwrap(),
            pin,
            decision: Arc::new(move |_, _| {
                calls.fetch_add(1, Ordering::SeqCst);
                accept
            }),
        }
    }

    #[test]
    fn remembered_identity_cannot_be_replaced_by_another_ca_valid_certificate() {
        let (roots, old, replacement) = fixture();
        let calls = Arc::new(AtomicUsize::new(0));
        let verify = verifier(roots, Some(fingerprint(&old)), calls.clone(), false);
        let name = ServerName::try_from("localhost").unwrap();
        assert!(
            verify
                .verifier
                .verify_server_cert(&replacement, &[], &name, &[], UnixTime::now())
                .is_ok(),
            "fixture must pass ordinary CA validation"
        );
        assert!(
            verify
                .verify_server_cert(&replacement, &[], &name, &[], UnixTime::now())
                .is_err()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(
            verify
                .verify_server_cert(&old, &[], &name, &[], UnixTime::now())
                .is_ok()
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "unchanged pin must not prompt"
        );
    }

    #[test]
    fn unknown_issuer_and_wrong_hostname_require_explicit_approval() {
        let (roots, cert, _) = fixture();
        let calls = Arc::new(AtomicUsize::new(0));
        let verify = verifier(roots, None, calls.clone(), false);
        let wrong = ServerName::try_from("wrong.invalid").unwrap();
        assert!(
            verify
                .verify_server_cert(&cert, &[], &wrong, &[], UnixTime::now())
                .is_err()
        );
        let stranger = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        assert!(
            verify
                .verify_server_cert(
                    stranger.cert.der(),
                    &[],
                    &ServerName::try_from("localhost").unwrap(),
                    &[],
                    UnixTime::now()
                )
                .is_err()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn tls_configuration_never_exports_session_keys() {
        let (roots, _, _) = fixture();
        let config = config_with_roots(roots, None, Arc::new(|_, _| false)).unwrap();
        assert!(!config.key_log.will_log("CLIENT_RANDOM"));
        assert!(!config.key_log.will_log("CLIENT_TRAFFIC_SECRET_0"));
    }

    #[test]
    fn real_rdp_handshakes_ignore_sslkeylogfile() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("tls-secrets.log");
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "session::tests::tls_and_nla_connections_render_pixels_and_deliver_input",
            ])
            .env("SSLKEYLOGFILE", &destination)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
        assert!(
            !destination.exists(),
            "RDP transport exported TLS session secrets"
        );
    }
}
