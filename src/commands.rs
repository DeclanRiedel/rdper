//! One command vocabulary for the palette, leader hints and pointer actions.
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    FindContacts,
    Palette,
    Help,
    FocusContacts,
    FocusRight,
    EnterRemote,
    NewContact,
    EditContact,
    SaveContact,
    DuplicateContact,
    FavoriteContact,
    DeleteContact,
    ImportContacts,
    ExportContacts,
    ServerTrust,
    SortName,
    SortRecent,
    Connect,
    CloseSession,
    Reconnect,
    NextSession,
    PreviousSession,
    ToggleSidebar,
    ToggleOptions,
    ToggleFullscreen,
    DisplaySettings,
    FitDesktop,
    ActualSize,
    ResizeDesktop,
    CtrlAltDelete,
    AltTab,
    SuperKey,
}

pub struct Entry {
    pub command: Command,
    pub id: &'static str,
    pub label: &'static str,
    pub keys: &'static str,
    pub alias: Option<&'static str>,
}

macro_rules! commands {
    ($($command:ident, $id:literal, $label:literal, $keys:literal $(, $alias:literal)?;)*) => {
        pub const ENTRIES: &[Entry] = &[$(Entry {
            command: Command::$command, id: $id, label: $label, keys: $keys,
            alias: commands!(@alias $($alias)?),
        },)*];
    };
    (@alias $alias:literal) => { Some($alias) };
    (@alias) => { None };
}
commands! {
    FindContacts, "contacts.find", "Find contacts", "fs";
    Palette, "commands.find", "Find a command", "fc";
    Help, "keyboard.reference", "Keyboard reference", "?";
    FocusContacts, "focus.contacts", "Focus contacts", "gc", "wh";
    FocusRight, "focus.desktop", "Focus desktop / connection form", "wl";
    EnterRemote, "session.capture", "Enter remote desktop", "gr";
    NewContact, "contacts.new", "New contact", "cn";
    EditContact, "contacts.edit", "Edit contact", "ce", "ge";
    SaveContact, "contacts.save", "Save contact", "cs";
    DuplicateContact, "contacts.duplicate", "Duplicate contact", "cd";
    FavoriteContact, "contacts.favorite", "Favorite / unfavorite contact", "cf";
    DeleteContact, "contacts.delete", "Delete contact…", "cx";
    ImportContacts, "contacts.import", "Import contacts…", "ci";
    ExportContacts, "contacts.export", "Export contacts…", "co";
    ServerTrust, "contacts.trust", "Server trust…", "ct";
    SortName, "contacts.sort-name", "Sort contacts by name", "ca";
    SortRecent, "contacts.sort-recent", "Sort contacts by recent connection", "cr";
    Connect, "session.connect", "Connect / enter selected session", "sc";
    CloseSession, "session.close", "Close selected connection", "sx";
    Reconnect, "session.reconnect", "Reconnect selected connection", "sr";
    NextSession, "session.next", "Next open session", "sn";
    PreviousSession, "session.previous", "Previous open session", "sp";
    ToggleSidebar, "view.sidebar", "Toggle sidebar", "vs";
    ToggleOptions, "view.options", "Connection options", "vo";
    ToggleFullscreen, "view.fullscreen", "Toggle fullscreen", "vm";
    DisplaySettings, "view.display", "Remote display options…", "vd";
    FitDesktop, "view.fit", "Fit desktop to window", "vf";
    ActualSize, "view.actual", "Actual desktop size", "va";
    ResizeDesktop, "view.resize", "Resize remote to window", "vr";
    CtrlAltDelete, "session.ctrl-alt-del", "Send Ctrl+Alt+Del", "sd";
    AltTab, "session.alt-tab", "Send Alt+Tab", "st";
    SuperKey, "session.super", "Send Windows / Super", "sw";
}

impl Command {
    pub fn entry(self) -> &'static Entry {
        ENTRIES
            .iter()
            .find(|entry| entry.command == self)
            .expect("command has metadata")
    }
}
impl Entry {
    pub fn bindings(&self) -> impl Iterator<Item = &'static str> {
        std::iter::once(self.keys).chain(self.alias)
    }
    pub fn shortcut(&self) -> String {
        format!(
            "Space {}",
            self.keys
                .chars()
                .map(|key| key.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        )
    }
    pub fn matches(&self, query: &str) -> bool {
        let terms: Vec<_> = query.split_whitespace().collect();
        let haystack = format!("{} {} {}", self.label, self.id, self.shortcut()).to_lowercase();
        terms
            .iter()
            .all(|term| haystack.contains(&term.to_lowercase()))
    }
}

#[derive(Default)]
pub struct Leader {
    pub prefix: Option<String>,
    pub invalid: bool,
}
pub struct Hint {
    pub key: char,
    pub label: &'static str,
    pub command: Option<Command>,
}
impl Leader {
    pub fn start(&mut self) {
        self.prefix = Some(String::new());
        self.invalid = false;
    }
    pub fn cancel(&mut self) {
        self.prefix = None;
        self.invalid = false;
    }
    pub fn back(&mut self) -> bool {
        self.invalid = false;
        if let Some(prefix) = &mut self.prefix
            && prefix.pop().is_some()
        {
            return false;
        }
        self.cancel();
        true
    }
    pub fn feed(&mut self, key: char) -> Option<Command> {
        let prefix = self.prefix.as_ref()?;
        let candidate = format!("{prefix}{key}");
        if let Some(entry) = ENTRIES
            .iter()
            .find(|entry| entry.bindings().any(|keys| keys == candidate))
        {
            self.cancel();
            return Some(entry.command);
        }
        if ENTRIES
            .iter()
            .any(|entry| entry.bindings().any(|keys| keys.starts_with(&candidate)))
        {
            self.prefix = Some(candidate);
            self.invalid = false;
        } else {
            self.invalid = true;
        }
        None
    }
    pub fn hints(&self) -> Vec<Hint> {
        let Some(prefix) = &self.prefix else {
            return Vec::new();
        };
        let mut hints = BTreeMap::new();
        for entry in ENTRIES {
            for keys in entry.bindings() {
                if let Some(rest) = keys.strip_prefix(prefix)
                    && let Some(key) = rest.chars().next()
                {
                    let leaf = rest.len() == key.len_utf8();
                    hints.entry(key).or_insert(Hint {
                        key,
                        label: if leaf { entry.label } else { family(key) },
                        command: leaf.then_some(entry.command),
                    });
                }
            }
        }
        hints.into_values().collect()
    }
}
fn family(key: char) -> &'static str {
    match key {
        'f' => "Find",
        'g' => "Go",
        'c' => "Contacts",
        's' => "Sessions",
        'v' => "View",
        'w' => "Panes",
        _ => "Commands",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vocabulary_has_unique_ids_and_noncolliding_reachable_bindings() {
        let mut ids = std::collections::HashSet::new();
        let mut bindings = Vec::new();
        for entry in ENTRIES {
            assert!(ids.insert(entry.id));
            for keys in entry.bindings() {
                assert!(!keys.is_empty());
                let mut leader = Leader::default();
                leader.start();
                let mut command = None;
                for key in keys.chars() {
                    command = leader.feed(key);
                }
                assert_eq!(command, Some(entry.command));
                assert!(leader.prefix.is_none());
                bindings.push(keys);
            }
        }
        for (index, left) in bindings.iter().enumerate() {
            for right in bindings.iter().skip(index + 1) {
                assert!(
                    !left.starts_with(right) && !right.starts_with(left),
                    "{left} / {right}"
                );
            }
        }
    }
    #[test]
    fn invalid_sequences_stay_owned_and_backspace_preserves_valid_prefix() {
        let mut leader = Leader::default();
        leader.start();
        assert_eq!(leader.feed('c'), None);
        assert_eq!(leader.feed('!'), None);
        assert!(leader.invalid);
        assert_eq!(leader.prefix.as_deref(), Some("c"));
        assert!(!leader.back());
        assert_eq!(leader.prefix.as_deref(), Some(""));
        assert_eq!(leader.feed('s'), None);
        assert_eq!(leader.feed('n'), Some(Command::NextSession));
        leader.start();
        assert!(leader.back());
        assert!(leader.prefix.is_none());
    }
    #[test]
    fn hints_and_search_use_the_same_registry() {
        let mut leader = Leader::default();
        leader.start();
        assert!(
            leader
                .hints()
                .iter()
                .any(|hint| hint.key == 'c' && hint.command.is_none())
        );
        leader.feed('c');
        assert!(
            leader
                .hints()
                .iter()
                .any(|hint| hint.command == Some(Command::DeleteContact))
        );
        assert!(Command::Connect.entry().matches("session.connect"));
        assert!(Command::NextSession.entry().matches("space s n"));
        assert!(!Command::NextSession.entry().matches("server trust"));
    }
}
