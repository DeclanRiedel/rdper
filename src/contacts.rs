//! Portable connection metadata. Credentials, local IDs and trust are never exported.
use crate::config::{DisplayMode, Endpoint, KeyboardLayout, Profile, Security};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::Path,
};

const BYTE_LIMIT: u64 = 4 * 1024 * 1024;
const CONTACT_LIMIT: usize = 1000;

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sort {
    #[default]
    Name,
    Recent,
}
impl Sort {
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Recent => "Recent",
        }
    }
}

pub fn sort(profiles: &mut [Profile], order: Sort) {
    use std::cmp::Reverse;
    profiles.sort_by_cached_key(|profile| {
        (
            Reverse(profile.favorite),
            Reverse(if order == Sort::Recent {
                profile.last_connected
            } else {
                None
            }),
            profile.title().to_lowercase(),
            profile.id,
        )
    });
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    format: String,
    version: u32,
    contacts: Vec<Contact>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Contact {
    name: String,
    address: String,
    username: String,
    domain: String,
    width: u16,
    height: u16,
    security: Security,
    display_mode: DisplayMode,
    zoom_percent: u16,
    keyboard_layout: KeyboardLayout,
    remote_scale: u32,
    auto_reconnect: bool,
    favorite: bool,
}
impl From<&Profile> for Contact {
    fn from(p: &Profile) -> Self {
        Self {
            name: p.name.clone(),
            address: p.address.clone(),
            username: p.username.clone(),
            domain: p.domain.clone(),
            width: p.width,
            height: p.height,
            security: p.security,
            display_mode: p.display_mode,
            zoom_percent: p.zoom_percent,
            keyboard_layout: p.keyboard_layout,
            remote_scale: p.remote_scale,
            auto_reconnect: p.auto_reconnect,
            favorite: p.favorite,
        }
    }
}
impl Contact {
    fn validate(&self) -> Result<()> {
        ensure!(
            [
                self.name.as_str(),
                &self.address,
                &self.username,
                &self.domain
            ]
            .iter()
            .all(|text| text.len() <= 512 && !text.chars().any(char::is_control)),
            "Contact metadata is too long or contains control characters."
        );
        Endpoint::parse(&self.address)?;
        ensure!(
            (640..=3840).contains(&self.width)
                && (480..=2160).contains(&self.height)
                && (50..=200).contains(&self.zoom_percent)
                && [100, 150, 200].contains(&self.remote_scale),
            "Invalid display preferences in contacts file."
        );
        Ok(())
    }
    fn into_profile(self) -> Result<Profile> {
        self.validate()?;
        Ok(Profile {
            name: self.name,
            address: self.address,
            username: self.username,
            domain: self.domain,
            width: self.width,
            height: self.height,
            security: self.security,
            display_mode: self.display_mode,
            zoom_percent: self.zoom_percent,
            keyboard_layout: self.keyboard_layout,
            remote_scale: self.remote_scale,
            auto_reconnect: self.auto_reconnect,
            favorite: self.favorite,
            remember_password: false,
            share_clipboard: false,
            ..Profile::default()
        })
    }
}

pub fn encode(profiles: &[Profile]) -> Result<Vec<u8>> {
    ensure!(
        profiles.len() <= CONTACT_LIMIT,
        "Export at most 1000 contacts at a time."
    );
    let contacts: Vec<_> = profiles.iter().map(Contact::from).collect();
    for contact in &contacts {
        contact.validate()?;
    }
    let bytes = serde_json::to_vec_pretty(&Archive {
        format: "rdper.contacts".into(),
        version: 1,
        contacts,
    })?;
    ensure!(
        bytes.len() <= BYTE_LIMIT as usize,
        "Contact export exceeds 4 MiB."
    );
    Ok(bytes)
}

pub fn decode(bytes: &[u8]) -> Result<Vec<Profile>> {
    ensure!(
        bytes.len() <= BYTE_LIMIT as usize,
        "Contacts file exceeds 4 MiB."
    );
    let archive: Archive = serde_json::from_slice(bytes).context("Invalid rdper contacts file.")?;
    ensure!(
        archive.format == "rdper.contacts" && archive.version == 1,
        "Unsupported contacts file format or version."
    );
    ensure!(
        archive.contacts.len() <= CONTACT_LIMIT,
        "Import at most 1000 contacts at a time."
    );
    archive
        .contacts
        .into_iter()
        .map(Contact::into_profile)
        .collect()
}

pub fn read(path: &Path) -> Result<Vec<Profile>> {
    ensure!(
        std::fs::symlink_metadata(path)?.file_type().is_file(),
        "Choose a regular contacts file."
    );
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    std::fs::File::open(path)?
        .take(BYTE_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    decode(&bytes)
}

pub fn export(path: &Path, profiles: &[Profile]) -> Result<()> {
    let bytes = encode(profiles)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file =
        tempfile::NamedTempFile::new_in(parent).context("Could not open export folder.")?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).context(
        "Could not export contacts. Choose a new filename; existing files are preserved.",
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_roundtrip_omits_vault_identity_trust_and_sharing() {
        let profile = Profile {
            name: "Lab".into(),
            address: "lab.example".into(),
            username: "alice".into(),
            remember_password: true,
            share_clipboard: true,
            favorite: true,
            last_connected: Some(12345),
            ..Profile::default()
        };
        let bytes = encode(std::slice::from_ref(&profile)).unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        for excluded in [
            "password",
            "certificate",
            "share_clipboard",
            "last_connected",
            &profile.id.to_string(),
        ] {
            assert!(!text.contains(excluded));
        }
        let imported = decode(&bytes).unwrap().pop().unwrap();
        assert_ne!(profile.id, imported.id);
        assert_eq!(imported.address, "lab.example");
        assert!(imported.favorite);
        assert!(!imported.remember_password && !imported.share_clipboard);
        assert!(imported.last_connected.is_none());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("contacts.json");
        export(&path, &[profile]).unwrap();
        assert_eq!(read(&path).unwrap().len(), 1);
        assert!(export(&path, &[]).is_err());
        assert_eq!(read(&path).unwrap().len(), 1);
    }
    #[test]
    fn imported_contacts_reject_trust_secrets_invalid_values_and_oversize() {
        let profile = Profile {
            address: "lab.example".into(),
            username: "alice".into(),
            ..Profile::default()
        };
        let value: serde_json::Value =
            serde_json::from_slice(&encode(&[profile]).unwrap()).unwrap();
        for (field, payload) in [
            ("password", serde_json::json!("secret")),
            ("certificates", serde_json::json!({})),
            ("id", serde_json::json!("injected")),
            ("width", serde_json::json!(0)),
            ("remote_scale", serde_json::json!(999)),
            ("name", serde_json::json!("bad\nname")),
        ] {
            let mut malicious = value.clone();
            malicious["contacts"][0][field] = payload;
            assert!(
                decode(&serde_json::to_vec(&malicious).unwrap()).is_err(),
                "{field}"
            );
        }
        let mut malicious = value;
        malicious["version"] = serde_json::json!(2);
        assert!(decode(&serde_json::to_vec(&malicious).unwrap()).is_err());
        assert!(decode(&vec![0; BYTE_LIMIT as usize + 1]).is_err());
    }
    #[test]
    fn contact_count_limit_is_enforced_before_export_and_after_decode() {
        let profile = Profile {
            address: "lab.example".into(),
            username: "alice".into(),
            ..Profile::default()
        };
        let mut value: serde_json::Value =
            serde_json::from_slice(&encode(std::slice::from_ref(&profile)).unwrap()).unwrap();
        let item = value["contacts"][0].clone();
        value["contacts"] = serde_json::Value::Array(vec![item; 1001]);
        assert!(decode(&serde_json::to_vec(&value).unwrap()).is_err());
        assert!(encode(&vec![profile; 1001]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn transfer_rejects_symlinks_and_never_overwrites_their_targets() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("private.json");
        let link = dir.path().join("contacts.json");
        std::fs::write(&target, "private fixture").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(read(&link).is_err());
        assert!(export(&link, &[]).is_err());
        assert_eq!(std::fs::read_to_string(target).unwrap(), "private fixture");
    }

    #[test]
    fn favorites_stay_first_and_recent_order_has_stable_name_ties() {
        let mut profiles = vec![
            Profile {
                name: "Z".into(),
                favorite: true,
                ..Profile::default()
            },
            Profile {
                name: "B".into(),
                last_connected: Some(5),
                ..Profile::default()
            },
            Profile {
                name: "A".into(),
                last_connected: Some(3),
                ..Profile::default()
            },
            Profile {
                name: "C".into(),
                last_connected: Some(1),
                ..Profile::default()
            },
        ];
        sort(&mut profiles, Sort::Recent);
        assert_eq!(
            profiles.iter().map(|p| p.title()).collect::<Vec<_>>(),
            vec!["Z", "B", "A", "C"]
        );
        sort(&mut profiles, Sort::Name);
        assert_eq!(
            profiles.iter().map(|p| p.title()).collect::<Vec<_>>(),
            vec!["Z", "A", "B", "C"]
        );
    }
}
