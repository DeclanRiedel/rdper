//! Failure categories and an allowlist-only report. Never serialize error payloads.
use crate::{config::Profile, reconnect::TransportFailure};
use serde::Serialize;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    Dns,
    Timeout,
    Refused,
    Network,
    Authentication,
    Security,
    Certificate,
    Protocol,
    Ended,
    Vault,
    Worker,
    Input,
}
impl Failure {
    pub fn title(self) -> &'static str {
        match self {
            Self::Dns => "Server name could not be resolved.",
            Self::Timeout => "Connection timed out.",
            Self::Refused => "Server refused the connection.",
            Self::Network => "Connection lost or server unreachable.",
            Self::Authentication => "Sign-in failed.",
            Self::Security => "No compatible secure RDP mode.",
            Self::Certificate => "Server identity could not be verified.",
            Self::Protocol => "Server sent unsupported or invalid RDP data.",
            Self::Ended => "Server ended the session.",
            Self::Vault => "Password vault unavailable.",
            Self::Worker => "Connection worker could not start.",
            Self::Input => "Connection could not keep up with input.",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            Self::Dns => "Check the hostname and VPN or DNS settings. Try the server's IP address.",
            Self::Timeout => "Check the server, VPN, firewall and RDP port, then retry.",
            Self::Refused => "Check the port and enable the server's RDP service, then retry.",
            Self::Network => "Check the network or VPN and server availability, then reconnect.",
            Self::Security => {
                "Confirm the server supports the selected NLA/TLS mode. Use TLS-only mode only for a server configured to require it."
            }
            Self::Authentication => {
                "Check username, domain, password and Remote Desktop permissions. Account or domain policy may also block sign-in."
            }
            Self::Certificate => {
                "Compare the fingerprint with the server administrator. Review remembered trust before retrying."
            }
            Self::Protocol => {
                "Check server compatibility or updates. Copy diagnostics when reporting this failure."
            }
            Self::Ended => {
                "The server may have signed out, restarted or disconnected this account. Reconnect when ready."
            }
            Self::Vault => {
                "Unlock the OS password vault and retry. No password was saved to a file."
            }
            Self::Worker => "Close unused sessions or restart rdper, then retry.",
            Self::Input => "Reconnect to release input state and continue.",
        }
    }
    pub fn transport(self) -> anyhow::Error {
        anyhow::Error::new(TransportFailure(self.title())).context(self)
    }
    pub fn from_error(error: &anyhow::Error) -> Self {
        if let Some(failure) = error.downcast_ref::<Self>() {
            return *failure;
        }
        for cause in error.chain() {
            if let Some(failure) = cause.downcast_ref::<Self>() {
                return *failure;
            }
            if let Some(connector) = cause.downcast_ref::<ironrdp::connector::ConnectorError>() {
                use ironrdp::connector::ConnectorErrorKind;
                if matches!(
                    connector.kind(),
                    ConnectorErrorKind::Credssp(_)
                        | ConnectorErrorKind::AccessDenied
                        | ConnectorErrorKind::EntraAuth(_)
                        | ConnectorErrorKind::Rdstls(_)
                ) {
                    return Self::Authentication;
                }
                if matches!(connector.kind(), ConnectorErrorKind::Negotiation(_)) {
                    return Self::Security;
                }
            }
        }
        if error.chain().any(|cause| cause.is::<TransportFailure>()) {
            Self::Network
        } else {
            Self::Protocol
        }
    }
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.title())
    }
}
impl std::error::Error for Failure {}

#[derive(Serialize)]
struct Report {
    app: &'static str,
    version: &'static str,
    os: &'static str,
    architecture: &'static str,
    failure: Failure,
    security: &'static str,
    width: u16,
    height: u16,
    remote_scale: u32,
    automatic_reconnect: bool,
    text_clipboard: bool,
}

pub fn report(failure: Failure, profile: &Profile, size: [u16; 2]) -> String {
    // Only fixed enums, build constants, booleans and numbers cross this boundary.
    // No error strings, hostnames, UUIDs, fingerprints, account names or environment.
    serde_json::to_string_pretty(&Report {
        app: "rdper",
        version: env!("CARGO_PKG_VERSION"),
        os: std::env::consts::OS,
        architecture: std::env::consts::ARCH,
        failure,
        security: profile.security.label(),
        width: size[0],
        height: size[1],
        remote_scale: profile.remote_scale,
        automatic_reconnect: profile.auto_reconnect,
        text_clipboard: profile.share_clipboard,
    })
    .expect("diagnostics contain only infallible scalar values")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authentication_classification_uses_typed_errors_not_payload_text() {
        let denied = ironrdp::connector::ConnectorError::new(
            "private-context",
            ironrdp::connector::ConnectorErrorKind::AccessDenied,
        );
        assert_eq!(
            Failure::from_error(&anyhow::Error::new(denied)),
            Failure::Authentication
        );
        assert_eq!(
            Failure::from_error(&anyhow::anyhow!(
                "AccessDenied password authentication certificate"
            )),
            Failure::Protocol
        );
    }

    #[test]
    fn failure_codes_survive_context_and_reports_exclude_private_data() {
        let error = Failure::Dns
            .transport()
            .context("sensitive-host private-user secret-password");
        assert_eq!(Failure::from_error(&error), Failure::Dns);
        let unknown = anyhow::anyhow!("sensitive-host private-user secret-password");
        assert_eq!(Failure::from_error(&unknown), Failure::Protocol);
        let profile = Profile {
            name: "private-contact".into(),
            address: "sensitive-host".into(),
            username: "private-user".into(),
            domain: "private-domain".into(),
            ..Profile::default()
        };
        let report = report(Failure::from_error(&error), &profile, [1600, 900]);
        for secret in [
            "sensitive-host",
            "private-user",
            "secret-password",
            "private-contact",
            "private-domain",
            &profile.id.to_string(),
        ] {
            assert!(!report.contains(secret));
        }
        let parsed: serde_json::Value = serde_json::from_str(&report).unwrap();
        assert_eq!(parsed["failure"], "dns");
        assert_eq!(parsed.as_object().unwrap().len(), 11);
    }
}
