//! Which projects compile on this computer directly and which in the sandbox (`tex::sandbox`).
//!
//! What VellTeX knows about a project is kept in its own settings folder (`trust.json`), never in the
//! project: a downloaded project must not be able to declare itself safe. A folder without an entry is
//! one that VellTeX did not create, i.e. not known to be safe. So whatever loses its entry (moved in the
//! file manager, restored from a backup) is sandboxed again rather than trusted by accident.

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Everything compiles locally, except projects the user put in the sandbox.
    Off,
    /// Projects not created here compile in the sandbox.
    Untrusted,
    /// Everything compiles in the sandbox, without exceptions.
    Always,
}

impl Mode {
    pub fn parse(s: Option<&str>) -> Mode {
        match s {
            Some("untrusted") => Mode::Untrusted,
            Some("always") => Mode::Always,
            _ => Mode::Off,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Untrusted => "untrusted",
            Mode::Always => "always",
        }
    }
}

/// The user's explicit decision about a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Choice {
    Sandbox,
    Local,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Entry {
    /// Created in VellTeX from a built-in template.
    pub created: bool,
    pub choice: Option<Choice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub sandbox: bool,
    /// "always" | "chosen" | "off" | "shared" | "created" | "unknown"
    pub reason: &'static str,
}

/// `shared`: collaborators can change the project's files.
pub fn decide(mode: Mode, entry: Entry, shared: bool) -> Decision {
    let d = |sandbox, reason| Decision { sandbox, reason };
    match (mode, entry.choice) {
        (Mode::Always, _) => d(true, "always"),
        (_, Some(c)) => d(c == Choice::Sandbox, "chosen"),
        (Mode::Off, None) => d(false, "off"),
        (Mode::Untrusted, None) if shared => d(true, "shared"),
        (Mode::Untrusted, None) if entry.created => d(false, "created"),
        (Mode::Untrusted, None) => d(true, "unknown"),
    }
}

pub struct TrustStore {
    path: PathBuf,
    entries: Mutex<BTreeMap<String, Entry>>,
}

impl TrustStore {
    pub fn load() -> Self {
        Self::load_from(crate::util::config_dir().join("trust.json"))
    }

    fn load_from(path: PathBuf) -> Self {
        // An unreadable file means no project is known to be safe.
        let entries = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        TrustStore { path, entries: Mutex::new(entries) }
    }

    pub fn get(&self, root: &Path) -> Entry {
        self.entries.lock().get(&crate::util::path_key(root)).copied().unwrap_or_default()
    }

    fn change(&self, f: impl FnOnce(&mut BTreeMap<String, Entry>)) -> anyhow::Result<()> {
        let mut g = self.entries.lock();
        let mut next = g.clone();
        f(&mut next);
        next.retain(|_, e| *e != Entry::default());
        if next != *g {
            crate::util::write_atomic(&self.path, serde_json::to_string_pretty(&next)?.as_bytes())?;
            *g = next;
        }
        Ok(())
    }

    pub fn set_created(&self, root: &Path) -> anyhow::Result<()> {
        self.change(|m| {
            m.insert(crate::util::path_key(root), Entry { created: true, choice: None });
        })
    }

    pub fn set_choice(&self, root: &Path, choice: Option<Choice>) -> anyhow::Result<()> {
        self.change(|m| m.entry(crate::util::path_key(root)).or_default().choice = choice)
    }

    /// The project is gone, or something else now lies in its place.
    pub fn forget(&self, root: &Path) -> anyhow::Result<()> {
        self.change(|m| {
            m.remove(&crate::util::path_key(root));
        })
    }

    /// `to` is a copy of `from`, and is treated the same.
    pub fn copy(&self, from: &Path, to: &Path) -> anyhow::Result<()> {
        let e = self.get(from);
        self.change(|m| {
            m.insert(crate::util::path_key(to), e);
        })
    }

    pub fn relocate(&self, from: &Path, to: &Path) -> anyhow::Result<()> {
        self.copy(from, to)?;
        self.forget(from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decisions() {
        let none = Entry::default();
        let own = Entry { created: true, choice: None };
        let local = Entry { created: false, choice: Some(Choice::Local) };
        let boxed = Entry { created: true, choice: Some(Choice::Sandbox) };
        let sandboxed = |m, e, s| decide(m, e, s).sandbox;

        assert!(!sandboxed(Mode::Off, none, true));
        assert!(sandboxed(Mode::Off, boxed, false), "a chosen sandbox holds even when the mode is off");

        assert!(sandboxed(Mode::Untrusted, none, false), "unknown means untrusted");
        assert!(!sandboxed(Mode::Untrusted, own, false));
        assert!(sandboxed(Mode::Untrusted, own, true), "others can edit it");
        assert!(!sandboxed(Mode::Untrusted, local, true));

        for e in [none, own, local, boxed] {
            assert!(sandboxed(Mode::Always, e, false), "always has no exceptions");
        }
        assert_eq!(Mode::parse(Some("typo")), Mode::Off);
        for m in [Mode::Off, Mode::Untrusted, Mode::Always] {
            assert_eq!(Mode::parse(Some(m.as_str())), m);
        }
    }

    #[test]
    fn entries_follow_projects_and_never_outlive_them() {
        let dir = std::env::temp_dir().join(format!("vt-trust-{}-{}", std::process::id(), crate::util::now_ms()));
        let file = dir.join("trust.json");
        let (a, b) = (dir.join("a"), dir.join("b"));
        let s = TrustStore::load_from(file.clone());
        s.set_created(&a).unwrap();
        s.set_choice(&a, Some(Choice::Sandbox)).unwrap();
        s.relocate(&a, &b).unwrap();
        assert_eq!(s.get(&a), Entry::default(), "a new project at the old place starts untrusted");
        assert_eq!(TrustStore::load_from(file.clone()).get(&b), Entry { created: true, choice: Some(Choice::Sandbox) });
        s.set_choice(&b, None).unwrap();
        assert_eq!(s.get(&b), Entry { created: true, choice: None });
        s.forget(&b).unwrap();
        assert_eq!(TrustStore::load_from(file.clone()).get(&b), Entry::default());
        std::fs::write(&file, "not json").unwrap();
        assert_eq!(TrustStore::load_from(file).get(&b), Entry::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
