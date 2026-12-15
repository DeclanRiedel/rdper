use std::sync::mpsc;

use eframe::egui;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::config::{Endpoint, Profile};

type VaultResult<T> = Result<T, String>;
const UNAVAILABLE: &str =
    "Could not access OS keyring. Unlock it and retry; password was not saved to a file.";

pub trait Vault: Send {
    fn load(&self, profile: &Profile) -> VaultResult<Option<Zeroizing<String>>>;
    fn save(&self, profile: &Profile, password: &str) -> VaultResult<()>;
    fn forget(&self, profile: &Profile) -> VaultResult<()>;
}

pub struct OsVault;

fn account(profile: &Profile) -> String {
    // Scope credentials to both contact ID and authentication target. Editing
    // a host/account must never reuse another server's password automatically.
    let endpoint = Endpoint::parse(&profile.address)
        .map(|endpoint| endpoint.key())
        .unwrap_or_else(|_| profile.address.clone());
    let mut identity = Sha256::new();
    for part in [
        endpoint.as_str(),
        profile.username.trim(),
        profile.domain.trim(),
    ] {
        identity.update((part.len() as u64).to_le_bytes());
        identity.update(part.as_bytes());
    }
    format!("{}:{:x}", profile.id, identity.finalize())
}

fn entry(profile: &Profile) -> VaultResult<keyring::Entry> {
    keyring::Entry::new("io.github.rdper", &account(profile)).map_err(|_| UNAVAILABLE.to_owned())
}

impl Vault for OsVault {
    fn load(&self, profile: &Profile) -> VaultResult<Option<Zeroizing<String>>> {
        match entry(profile)?.get_password() {
            Ok(password) => Ok(Some(Zeroizing::new(password))),
            Err(keyring::Error::NoEntry) => Ok(None),
            // Do not expose backend error payloads: encoding errors may contain
            // secret bytes and ambiguous-entry errors can expose attributes.
            Err(_) => Err(UNAVAILABLE.to_owned()),
        }
    }

    fn save(&self, profile: &Profile, password: &str) -> VaultResult<()> {
        entry(profile)?
            .set_password(password)
            .map_err(|_| UNAVAILABLE.to_owned())
    }

    fn forget(&self, profile: &Profile) -> VaultResult<()> {
        match entry(profile)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => {
                Err("Could not remove password from OS keyring. Unlock it and retry.".to_owned())
            }
        }
    }
}

enum Request {
    Load(Profile, u64),
    Save(Profile, Option<Profile>, Zeroizing<String>),
    Forget(Profile),
}

pub enum Reply {
    Loaded {
        id: Uuid,
        revision: u64,
        result: VaultResult<Option<Zeroizing<String>>>,
    },
    Saved {
        id: Uuid,
        result: VaultResult<()>,
    },
    Forgotten {
        id: Uuid,
        result: VaultResult<()>,
    },
}

pub struct Worker {
    sender: mpsc::SyncSender<Request>,
    pub replies: mpsc::Receiver<Reply>,
}

impl Worker {
    pub fn new(ctx: egui::Context) -> Self {
        Self::with_vault(ctx, Box::new(OsVault))
    }

    pub(crate) fn with_vault(ctx: egui::Context, vault: Box<dyn Vault>) -> Self {
        let (sender, requests) = mpsc::sync_channel(16);
        let (results, replies) = mpsc::channel();
        // Serialize operations on a dedicated thread. Keyring unlock prompts
        // and slow D-Bus calls must not block repainting or RDP input.
        std::thread::spawn(move || {
            for request in requests {
                let reply = match request {
                    Request::Load(profile, revision) => Reply::Loaded {
                        id: profile.id,
                        revision,
                        result: vault.load(&profile),
                    },
                    Request::Save(profile, previous, password) => {
                        let result = (|| {
                            if !profile.remember_password {
                                vault.forget(&profile)?;
                            } else if !password.is_empty() {
                                vault.save(&profile, &password)?;
                            }
                            if let Some(previous) = previous
                                && account(&previous) != account(&profile)
                            {
                                vault.forget(&previous)?;
                            }
                            Ok(())
                        })();
                        Reply::Saved {
                            id: profile.id,
                            result,
                        }
                    }
                    Request::Forget(profile) => Reply::Forgotten {
                        id: profile.id,
                        result: vault.forget(&profile),
                    },
                };
                if results.send(reply).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self { sender, replies }
    }

    pub fn load(&self, profile: Profile, revision: u64) -> VaultResult<()> {
        self.sender
            .try_send(Request::Load(profile, revision))
            .map_err(queue_error)
    }

    pub fn save(
        &self,
        profile: Profile,
        previous: Option<Profile>,
        password: Zeroizing<String>,
    ) -> VaultResult<()> {
        self.sender
            .try_send(Request::Save(profile, previous, password))
            .map_err(queue_error)
    }

    pub fn forget(&self, profile: Profile) -> VaultResult<()> {
        self.sender
            .try_send(Request::Forget(profile))
            .map_err(queue_error)
    }
}

fn queue_error(error: mpsc::TrySendError<Request>) -> String {
    match error {
        mpsc::TrySendError::Full(_) => "Password service is busy. Retry shortly.".into(),
        mpsc::TrySendError::Disconnected(_) => "Password worker stopped.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::HashMap, sync::Mutex, time::Duration};

    #[derive(Default)]
    struct MemoryVault(Mutex<HashMap<String, Zeroizing<String>>>);
    impl Vault for MemoryVault {
        fn load(&self, profile: &Profile) -> VaultResult<Option<Zeroizing<String>>> {
            Ok(self.0.lock().unwrap().get(&account(profile)).cloned())
        }
        fn save(&self, profile: &Profile, password: &str) -> VaultResult<()> {
            self.0
                .lock()
                .unwrap()
                .insert(account(profile), Zeroizing::new(password.into()));
            Ok(())
        }
        fn forget(&self, profile: &Profile) -> VaultResult<()> {
            self.0.lock().unwrap().remove(&account(profile));
            Ok(())
        }
    }

    #[test]
    fn worker_saves_loads_and_forgets_without_profile_secrets() {
        let worker = Worker::with_vault(egui::Context::default(), Box::<MemoryVault>::default());
        let mut profile = Profile {
            address: "server".into(),
            username: "alice".into(),
            ..Profile::default()
        };
        worker
            .save(profile.clone(), None, Zeroizing::new("test-only".into()))
            .unwrap();
        assert!(matches!(
            worker.replies.recv_timeout(Duration::from_secs(2)).unwrap(),
            Reply::Saved { result: Ok(()), .. }
        ));
        worker.load(profile.clone(), 1).unwrap();
        assert!(
            matches!(worker.replies.recv_timeout(Duration::from_secs(2)).unwrap(), Reply::Loaded { revision: 1, result: Ok(Some(password)), .. } if password.as_str() == "test-only")
        );
        assert!(
            !serde_json::to_string(&profile)
                .unwrap()
                .contains("test-only")
        );
        let mut changed = profile.clone();
        changed.address = "another-server".into();
        worker.load(changed, 2).unwrap();
        assert!(matches!(
            worker.replies.recv_timeout(Duration::from_secs(2)).unwrap(),
            Reply::Loaded {
                result: Ok(None),
                ..
            }
        ));
        profile.remember_password = false;
        worker
            .save(profile.clone(), None, Zeroizing::new(String::new()))
            .unwrap();
        assert!(matches!(
            worker.replies.recv_timeout(Duration::from_secs(2)).unwrap(),
            Reply::Saved { result: Ok(()), .. }
        ));
        worker.load(profile, 3).unwrap();
        assert!(matches!(
            worker.replies.recv_timeout(Duration::from_secs(2)).unwrap(),
            Reply::Loaded {
                result: Ok(None),
                ..
            }
        ));
    }

    #[test]
    fn changing_authentication_target_moves_secret_without_reusing_old_entry() {
        let worker = Worker::with_vault(egui::Context::default(), Box::<MemoryVault>::default());
        let old = Profile {
            address: "server".into(),
            username: "alice".into(),
            ..Profile::default()
        };
        worker
            .save(old.clone(), None, Zeroizing::new("old-secret".into()))
            .unwrap();
        assert!(matches!(
            worker.replies.recv_timeout(Duration::from_secs(2)).unwrap(),
            Reply::Saved { result: Ok(()), .. }
        ));
        let mut changed = old.clone();
        changed.username = "bob".into();
        worker
            .save(
                changed.clone(),
                Some(old.clone()),
                Zeroizing::new("new-secret".into()),
            )
            .unwrap();
        assert!(matches!(
            worker.replies.recv_timeout(Duration::from_secs(2)).unwrap(),
            Reply::Saved { result: Ok(()), .. }
        ));
        worker.load(old, 0).unwrap();
        assert!(matches!(
            worker.replies.recv_timeout(Duration::from_secs(2)).unwrap(),
            Reply::Loaded {
                result: Ok(None),
                ..
            }
        ));
        worker.load(changed, 1).unwrap();
        assert!(
            matches!(worker.replies.recv_timeout(Duration::from_secs(2)).unwrap(), Reply::Loaded { result: Ok(Some(password)), .. } if password.as_str() == "new-secret")
        );
    }

    #[test]
    fn unavailable_keyring_reports_failure_and_worker_remains_usable() {
        struct Unavailable;
        impl Vault for Unavailable {
            fn load(&self, _: &Profile) -> VaultResult<Option<Zeroizing<String>>> {
                Err(UNAVAILABLE.into())
            }
            fn save(&self, _: &Profile, _: &str) -> VaultResult<()> {
                Err(UNAVAILABLE.into())
            }
            fn forget(&self, _: &Profile) -> VaultResult<()> {
                Err(UNAVAILABLE.into())
            }
        }
        let worker = Worker::with_vault(egui::Context::default(), Box::new(Unavailable));
        let profile = Profile::default();
        worker
            .save(
                profile.clone(),
                None,
                Zeroizing::new("private-secret".into()),
            )
            .unwrap();
        assert!(
            matches!(worker.replies.recv_timeout(Duration::from_secs(2)).unwrap(), Reply::Saved { result: Err(error), .. } if error == UNAVAILABLE)
        );
        worker.load(profile.clone(), 1).unwrap();
        assert!(
            matches!(worker.replies.recv_timeout(Duration::from_secs(2)).unwrap(), Reply::Loaded { result: Err(error), .. } if error == UNAVAILABLE)
        );
        worker.forget(profile).unwrap();
        assert!(
            matches!(worker.replies.recv_timeout(Duration::from_secs(2)).unwrap(), Reply::Forgotten { result: Err(error), .. } if error == UNAVAILABLE)
        );
    }

    #[test]
    #[ignore = "requires a private Secret Service/Keychain test session"]
    fn system_keyring_roundtrip() {
        assert_eq!(
            std::env::var("RDPER_PRIVATE_KEYRING_TEST").as_deref(),
            Ok("1")
        );
        let profile = Profile {
            address: "test.invalid".into(),
            username: "test".into(),
            ..Profile::default()
        };
        OsVault.save(&profile, "test-only-secret").unwrap();
        assert_eq!(
            OsVault.load(&profile).unwrap().unwrap().as_str(),
            "test-only-secret"
        );
        OsVault.forget(&profile).unwrap();
        assert!(OsVault.load(&profile).unwrap().is_none());
    }
}
