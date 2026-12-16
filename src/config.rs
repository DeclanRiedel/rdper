use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::Ipv6Addr,
    path::PathBuf,
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Security {
    Negotiate,
    #[default]
    Nla,
    Tls,
}

impl Security {
    pub fn label(self) -> &'static str {
        match self {
            Self::Negotiate => "Allow TLS fallback",
            Self::Nla => "NLA required",
            Self::Tls => "TLS (for xrdp)",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: Uuid,
    pub name: String,
    pub address: String,
    pub username: String,
    pub domain: String,
    pub width: u16,
    pub height: u16,
    pub security: Security,
    pub remember_password: bool,
    pub display_mode: DisplayMode,
    pub zoom_percent: u16,
    pub keyboard_layout: KeyboardLayout,
    pub auto_reconnect: bool,
    pub share_clipboard: bool,
    pub remote_scale: u32,
    pub favorite: bool,
    pub last_connected: Option<u64>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: String::new(),
            address: String::new(),
            username: String::new(),
            domain: String::new(),
            width: 1600,
            height: 900,
            security: Security::default(),
            remember_password: true,
            display_mode: DisplayMode::default(),
            zoom_percent: 100,
            keyboard_layout: KeyboardLayout::default(),
            auto_reconnect: true,
            share_clipboard: false,
            remote_scale: 100,
            favorite: false,
            last_connected: None,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DisplayMode {
    #[default]
    Fit,
    Actual,
    Resize,
}

pub const RESOLUTIONS: &[[u16; 2]] = &[
    [1280, 720],
    [1366, 768],
    [1600, 900],
    [1920, 1080],
    [2560, 1440],
    [3840, 2160],
];

pub fn normalized_size(width: u16, height: u16) -> [u16; 2] {
    [width.clamp(640, 3840) & !1, height.clamp(480, 2160)]
}

impl Profile {
    pub fn duplicate(&self) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: format!("{} copy", self.title()),
            last_connected: None,
            ..self.clone()
        }
    }
    pub fn title(&self) -> &str {
        if self.name.trim().is_empty() {
            &self.address
        } else {
            &self.name
        }
    }

    pub fn validate(&self) -> Result<Endpoint> {
        ensure!(
            [100, 150, 200].contains(&self.remote_scale),
            "Remote scale must be 100%, 150%, or 200%."
        );
        ensure!(!self.username.trim().is_empty(), "Enter a username.");
        ensure!(
            (640..=3840).contains(&self.width) && (480..=2160).contains(&self.height),
            "Desktop size must be between 640 × 480 and 3840 × 2160."
        );
        Endpoint::parse(&self.address)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyboardLayout {
    #[default]
    Us,
    Uk,
    German,
    French,
    Spanish,
    Dvorak,
}

impl KeyboardLayout {
    pub const ALL: [Self; 6] = [
        Self::Us,
        Self::Uk,
        Self::German,
        Self::French,
        Self::Spanish,
        Self::Dvorak,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Us => "English (US)",
            Self::Uk => "English (UK)",
            Self::German => "German",
            Self::French => "French",
            Self::Spanish => "Spanish",
            Self::Dvorak => "US Dvorak",
        }
    }
    pub fn id(self) -> u32 {
        match self {
            Self::Us => 0x0409,
            Self::Uk => 0x0809,
            Self::German => 0x0407,
            Self::French => 0x040c,
            Self::Spanish => 0x040a,
            Self::Dvorak => 0x0001_0409,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
}

impl Endpoint {
    pub fn parse(address: &str) -> Result<Self> {
        ensure!(
            !address.chars().any(char::is_control),
            "Server address contains control characters."
        );
        let address = address.trim();
        ensure!(!address.is_empty(), "Enter a server address.");
        ensure!(
            address.len() <= 512
                && !address
                    .chars()
                    .any(|ch| ch.is_whitespace() || ch.is_control())
                && !address.contains(['/', '@', '?', '#']),
            "Use a hostname or IP address, optionally followed by :port."
        );
        let (host, port) = if let Some(rest) = address.strip_prefix('[') {
            let (host, tail) = rest
                .split_once(']')
                .context("Close the IPv6 address with ].")?;
            host.parse::<Ipv6Addr>().context("Invalid IPv6 address.")?;
            let port = if tail.is_empty() {
                3389
            } else {
                tail.strip_prefix(':')
                    .context("Use [IPv6]:port.")?
                    .parse()?
            };
            (host.to_owned(), port)
        } else if address.parse::<Ipv6Addr>().is_ok() {
            (address.to_owned(), 3389)
        } else if let Some((host, port)) = address.split_once(':') {
            (
                host.to_owned(),
                port.parse()
                    .context("Port must be a number from 1 to 65535.")?,
            )
        } else {
            (address.to_owned(), 3389)
        };
        ensure!(
            !host.is_empty() && !host.contains(['[', ']', ':']) || host.parse::<Ipv6Addr>().is_ok(),
            "Invalid server address."
        );
        ensure!(port != 0, "Port must be a number from 1 to 65535.");
        Ok(Self {
            host: host.to_lowercase(),
            port,
        })
    }

    pub fn key(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub connections: Vec<Profile>,
    pub certificates: BTreeMap<String, String>,
    pub contact_sort: crate::contacts::Sort,
}

pub struct Store {
    pub path: PathBuf,
}

impl Store {
    pub fn new() -> Result<Self> {
        let dirs = directories::ProjectDirs::from("io", "rdper", "rdper")
            .context("Could not locate the user configuration directory.")?;
        Ok(Self {
            path: dirs.config_dir().join("connections.json"),
        })
    }

    pub fn load(&self) -> Result<Settings> {
        match std::fs::File::open(&self.path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
                ensure!(
                    bytes.len() <= 4 * 1024 * 1024,
                    "Configuration exceeds 4 MiB. The file has been left untouched."
                );
                serde_json::from_slice(&bytes).with_context(|| {
                    format!(
                        "Could not read {}. The file has been left untouched.",
                        self.path.display()
                    )
                })
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(error) => Err(error).context("Could not load saved connections."),
        }
    }

    pub fn save(&self, settings: &Settings) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(settings)?;
        ensure!(
            bytes.len() <= 4 * 1024 * 1024,
            "Connections exceed the 4 MiB storage limit."
        );
        let parent = self.path.parent().context("Invalid configuration path.")?;
        std::fs::create_dir_all(parent)?;
        // Write beside the destination, then atomically replace it. A failed save
        // must never truncate the last good set of connections.
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(&self.path)
            .context("Could not save connections.")?;
        Ok(())
    }
}

pub fn check_loaded_settings(settings: &Settings) -> Result<()> {
    let mut ids = std::collections::HashSet::new();
    for profile in &settings.connections {
        if !ids.insert(profile.id) {
            bail!("Saved connections contain duplicate IDs. Fix connections.json before saving.");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_configuration_is_rejected_without_overwriting_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connections.json");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(4 * 1024 * 1024 + 1)
            .unwrap();
        assert!(
            Store { path: path.clone() }
                .load()
                .err()
                .unwrap()
                .to_string()
                .contains("4 MiB")
        );
        assert_eq!(std::fs::metadata(path).unwrap().len(), 4 * 1024 * 1024 + 1);
    }

    #[test]
    fn new_contacts_require_nla_and_addresses_reject_control_characters() {
        assert!(Profile::default().security == Security::Nla);
        for address in [
            "server\0other",
            "server\r\n",
            "server\u{7f}",
            "server\u{1b}[31m",
        ] {
            assert!(Endpoint::parse(address).is_err(), "{address:?}");
        }
    }

    #[test]
    fn old_profiles_gain_safe_display_defaults_without_password_fields() {
        let profile: Profile =
            serde_json::from_str(r#"{"address":"server","username":"alice"}"#).unwrap();
        assert!(profile.display_mode == DisplayMode::Fit);
        assert_eq!(profile.zoom_percent, 100);
        assert!(profile.remember_password);
        assert_eq!(normalized_size(801, 601), [800, 601]);
        assert_eq!(normalized_size(0, u16::MAX), [640, 2160]);
        assert!(
            serde_json::to_value(profile)
                .unwrap()
                .get("password")
                .is_none()
        );
    }

    #[test]
    fn endpoints_cover_hostnames_ports_and_ipv6() {
        for (address, key) in [
            (" Server.Example ", "server.example:3389"),
            ("10.0.0.8:3390", "10.0.0.8:3390"),
            ("[2001:db8::1]:3390", "[2001:db8::1]:3390"),
            ("::1", "[::1]:3389"),
            ("[::1]", "[::1]:3389"),
        ] {
            assert_eq!(Endpoint::parse(address).unwrap().key(), key);
        }
        for invalid in [
            "",
            ":3389",
            "rdp://server",
            "server:0",
            "server:65536",
            "server:no",
            "bad host",
            "[::1",
            "user@host",
            "[::1]junk",
        ] {
            assert!(Endpoint::parse(invalid).is_err(), "accepted {invalid}");
        }
    }

    #[test]
    fn corrupt_configuration_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            path: dir.path().join("connections.json"),
        };
        std::fs::write(&store.path, "broken").unwrap();
        assert!(store.load().is_err());
        assert_eq!(std::fs::read_to_string(&store.path).unwrap(), "broken");
    }

    #[test]
    fn saved_connections_roundtrip_and_replace_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            path: dir.path().join("nested/connections.json"),
        };
        assert!(store.load().unwrap().connections.is_empty());
        let profile = Profile {
            address: "server".into(),
            username: "alice".into(),
            ..Profile::default()
        };
        let id = profile.id;
        let mut settings = Settings {
            connections: vec![profile],
            ..Settings::default()
        };
        store.save(&settings).unwrap();
        assert_eq!(store.load().unwrap().connections[0].id, id);
        let json = std::fs::read_to_string(&store.path).unwrap();
        assert!(
            serde_json::from_str::<serde_json::Value>(&json).unwrap()["connections"][0]
                .get("password")
                .is_none()
        );
        settings.connections.clear();
        store.save(&settings).unwrap();
        assert!(store.load().unwrap().connections.is_empty());
    }
}
