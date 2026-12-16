//! Import connection metadata only. Passwords and certificate trust never migrate.
use crate::config::{Endpoint, Profile, Security, normalized_size};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const FILE_LIMIT: u64 = 64 * 1024;
const CONTACT_LIMIT: usize = 1000;

pub fn default_path() -> PathBuf {
    directories::BaseDirs::new()
        .map(|dirs| dirs.data_local_dir().join("remmina"))
        .unwrap_or_default()
}

pub fn read(path: &Path) -> Result<Vec<Profile>> {
    let metadata = std::fs::symlink_metadata(path).context("Could not open Remmina path.")?;
    ensure!(
        !metadata.file_type().is_symlink(),
        "Choose a regular Remmina file or folder, not a symlink."
    );
    let mut files = Vec::new();
    if metadata.is_dir() {
        for entry in std::fs::read_dir(path).context("Could not open import folder.")? {
            let entry = entry?;
            // Never follow symlinks, recurse, or open special files.
            if entry.file_type()?.is_file()
                && entry.path().extension().is_some_and(|ext| ext == "remmina")
            {
                files.push(entry.path());
                ensure!(
                    files.len() <= CONTACT_LIMIT,
                    "Import at most 1000 contacts at a time."
                );
            }
        }
        files.sort();
    } else {
        ensure!(
            std::fs::symlink_metadata(path)?.file_type().is_file(),
            "Choose a regular Remmina file or folder."
        );
        files.push(path.to_owned());
    }
    let mut profiles = Vec::new();
    for file in files {
        let mut bytes = Zeroizing::new(Vec::new());
        std::fs::File::open(&file)?
            .take(FILE_LIMIT + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= FILE_LIMIT as usize,
            "A Remmina file exceeds 64 KiB."
        );
        let text = std::str::from_utf8(&bytes).context("Remmina file is not UTF-8.")?;
        if let Some(profile) = parse(text)? {
            profiles.push(profile);
        }
    }
    Ok(profiles)
}

pub(crate) fn parse(text: &str) -> Result<Option<Profile>> {
    let mut section = false;
    let mut fields = BTreeMap::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line == "[remmina]";
            continue;
        }
        if section
            && !line.starts_with(['#', ';'])
            && let Some((key, value)) = line.split_once('=')
        {
            // Whitelist metadata; secret values are never retained in the map.
            if [
                "protocol",
                "name",
                "server",
                "username",
                "domain",
                "security",
                "resolution_width",
                "resolution_height",
                "ssh_tunnel_enabled",
            ]
            .contains(&key)
            {
                ensure!(
                    value.len() <= 512 && !value.chars().any(char::is_control),
                    "Remmina metadata is too long or contains control characters."
                );
                fields.insert(key, value);
            }
        }
    }
    if fields.get("protocol") != Some(&"RDP") {
        return Ok(None);
    }
    ensure!(
        !matches!(fields.get("ssh_tunnel_enabled"), Some(&"1") | Some(&"true")),
        "SSH-tunnel contacts require a tunnel configured separately."
    );
    let address = fields
        .get("server")
        .context("RDP contact has no server.")?
        .to_string();
    Endpoint::parse(&address)?;
    let size = normalized_size(
        fields
            .get("resolution_width")
            .and_then(|s| s.parse().ok())
            .unwrap_or(1600),
        fields
            .get("resolution_height")
            .and_then(|s| s.parse().ok())
            .unwrap_or(900),
    );
    let profile = Profile {
        name: fields.get("name").unwrap_or(&"").to_string(),
        address,
        username: fields.get("username").unwrap_or(&"").to_string(),
        domain: fields.get("domain").unwrap_or(&"").to_string(),
        security: if fields.get("security") == Some(&"tls") {
            Security::Tls
        } else {
            Security::Nla
        },
        width: size[0],
        height: size[1],
        ..Profile::default()
    };
    Ok(Some(profile))
}

pub fn merge(existing: &mut Vec<Profile>, incoming: Vec<Profile>) -> usize {
    let before = existing.len();
    for profile in incoming {
        if !existing.iter().any(|old| {
            Endpoint::parse(&old.address).ok() == Endpoint::parse(&profile.address).ok()
                && old.username == profile.username
                && old.domain == profile.domain
        }) {
            existing.push(profile);
        }
    }
    existing.len() - before
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_is_metadata_only_deduplicated_and_never_weakens_security() {
        let profile = parse("[remmina]\nprotocol=RDP\nserver=SERVER:3389\nusername=alice\npassword=secret\nsecurity=rdp\nclipboard=1\n").unwrap().unwrap();
        assert!(profile.security == Security::Nla);
        assert!(!profile.share_clipboard);
        assert!(!serde_json::to_string(&profile).unwrap().contains("secret"));
        let mut existing = vec![profile.clone()];
        assert_eq!(merge(&mut existing, vec![profile]), 0);
        assert!(parse("[remmina]\nprotocol=RDP\nserver=host\nssh_tunnel_enabled=1").is_err());
    }
    #[test]
    fn duplication_has_new_credential_identity() {
        let old = Profile {
            address: "host".into(),
            username: "alice".into(),
            ..Profile::default()
        };
        let copy = old.duplicate();
        assert_ne!(old.id, copy.id);
        assert_eq!(copy.address, old.address);
    }
}
