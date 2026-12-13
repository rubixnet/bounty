//! Ownership receipts shared by the packaged installers.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[cfg(target_os = "macos")]
use super::unix_release::homebrew;
use super::{profile, settings};
use crate::claude_code::pause::Command as HarnessCommand;
use crate::fsutil::write_owner_only;

const SCHEMA: u32 = 1;

pub(super) fn harness_files(commands: &Path, profiles: &[PathBuf]) -> Vec<Candidate> {
    HarnessCommand::ALL
        .iter()
        .map(|command| (Kind::Command, commands.join(command.file_name)))
        .chain(
            profiles
                .iter()
                .cloned()
                .map(|path| (Kind::TokenBlock, path)),
        )
        .collect()
}

pub(super) type Candidate = (Kind, PathBuf);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    Binary,
    #[cfg(not(windows))]
    LoginFile,
    #[cfg(not(windows))]
    LoginLink,
    #[cfg(windows)]
    LoginValue,
    #[cfg(windows)]
    TokenValue,
    ClaudeHooks,
    ClaudeBackup,
    Command,
    #[serde(rename = "opencode_plugin", alias = "open_code_plugin")]
    OpenCodePlugin,
    TokenBlock,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Origin {
    Created,
    PreExisting,
    Modified,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Fingerprint {
    pub(super) target: PathBuf,
    pub(super) sha256: Option<String>,
    #[cfg(target_os = "linux")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    link_parent: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hook_hashes: Vec<String>,
    #[cfg(windows)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hook_events: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Entry {
    pub(super) kind: Kind,
    pub(super) path: PathBuf,
    pub(super) origin: Origin,
    pub(super) fingerprint: Fingerprint,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Receipt {
    #[serde(skip)]
    pub(super) dir: PathBuf,
    #[serde(skip)]
    file: &'static str,
    schema: u32,
    version: String,
    #[cfg(target_os = "macos")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) homebrew: Option<homebrew::Package>,
    pub(super) entries: Vec<Entry>,
}

impl Receipt {
    #[cfg(target_os = "linux")]
    pub(super) const FILE: &str = "install-linux.json";
    #[cfg(target_os = "macos")]
    pub(super) const FILE: &str = "install-macos.json";
    #[cfg(windows)]
    pub(super) const FILE: &str = "install-windows.json";
    #[cfg(target_os = "macos")]
    pub(super) const HOMEBREW_FILE: &str = "install-homebrew.json";

    pub(super) fn load(dir: &Path) -> Result<Self, String> {
        Self::load_from(dir, Self::FILE)
    }

    pub(super) fn path(&self) -> PathBuf {
        self.dir.join(self.file)
    }

    pub(super) fn load_from(dir: &Path, file: &'static str) -> Result<Self, String> {
        let bytes = match fs::read(dir.join(file)) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("cannot read {file}: {e}")),
        };
        Self::from_bytes(dir, file, bytes.as_deref())
    }

    pub(super) fn from_bytes(
        dir: &Path,
        file: &'static str,
        bytes: Option<&[u8]>,
    ) -> Result<Self, String> {
        let version = env!("CARGO_PKG_VERSION");
        let mut receipt = match bytes {
            Some(bytes) => {
                serde_json::from_slice::<Self>(bytes).map_err(|e| format!("invalid {file}: {e}"))?
            }
            None => Self {
                dir: dir.to_owned(),
                file,
                schema: SCHEMA,
                version: version.to_owned(),
                #[cfg(target_os = "macos")]
                homebrew: None,
                entries: Vec::new(),
            },
        };
        if receipt.schema != SCHEMA {
            return Err(format!(
                "existing {file} is for a different installer schema"
            ));
        }
        receipt.dir = dir.to_owned();
        receipt.file = file;
        Ok(receipt)
    }

    pub(super) fn record(
        &mut self,
        files: &[Candidate],
        before: Vec<Option<Fingerprint>>,
    ) -> Result<(), String> {
        for (((kind, path), before), after) in files.iter().zip(before).zip(snapshot(files)?) {
            self.observe(*kind, path, before, after);
        }
        self.save()
    }

    pub(super) fn observe(
        &mut self,
        kind: Kind,
        path: &Path,
        before: Option<Fingerprint>,
        after: Option<Fingerprint>,
    ) {
        let index = self
            .entries
            .iter()
            .position(|entry| entry.kind == kind && entry.path == *path);
        let previous = index.map(|index| self.entries.remove(index));
        if let Some(fingerprint) = after {
            let origin = match before {
                Some(old)
                    if previous
                        .as_ref()
                        .is_some_and(|entry| entry.fingerprint.matches_entry(&old, path)) =>
                {
                    previous.expect("matching receipt entry").origin
                }
                None => Origin::Created,
                Some(old) if old == fingerprint && previous.is_none() => Origin::PreExisting,
                Some(_) => Origin::Modified,
            };
            let entry = Entry {
                kind,
                path: path.to_owned(),
                origin,
                fingerprint,
            };
            self.entries
                .insert(index.unwrap_or(self.entries.len()), entry);
        }
    }

    pub(super) fn allowed_changes(
        &self,
        files: &[Candidate],
        before: &[Option<Fingerprint>],
    ) -> impl Fn(&Path) -> bool + use<> {
        let mut keep = Vec::new();
        if self.preserve_existing() {
            for ((kind, path), fingerprint) in files.iter().zip(before) {
                if let Some(fingerprint) = fingerprint
                    && *kind != Kind::ClaudeBackup
                    && !self.entries.iter().any(|entry| {
                        entry.kind == *kind
                            && entry.path == *path
                            && matches!(entry.origin, Origin::Created)
                            && entry.fingerprint.matches_entry(fingerprint, path)
                    })
                {
                    eprintln!(
                        "Traction install: keeping pre-existing or edited {}",
                        path.display()
                    );
                    keep.push(path.clone());
                }
            }
        }
        move |path| !keep.iter().any(|unchanged| unchanged == path)
    }

    fn preserve_existing(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.homebrew.is_some()
        }
        #[cfg(not(target_os = "macos"))]
        {
            cfg!(windows)
        }
    }

    pub(super) fn owns(&self, kind: Kind, path: &Path, current: &Option<Fingerprint>) -> bool {
        current.as_ref().is_some_and(|current| {
            self.entries.iter().any(|entry| {
                entry.kind == kind
                    && entry.path == path
                    && entry.fingerprint.matches_entry(current, path)
                    && !matches!(entry.origin, Origin::Modified)
            })
        })
    }

    pub(super) fn save(&mut self) -> Result<(), String> {
        self.version = env!("CARGO_PKG_VERSION").to_owned();
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        write_owner_only(&self.dir, self.file, &bytes)
            .map_err(|e| format!("cannot write {}: {e}", self.file))
    }
}

pub(super) fn snapshot(files: &[Candidate]) -> Result<Vec<Option<Fingerprint>>, String> {
    files
        .iter()
        .map(|(kind, path)| {
            fingerprint(*kind, path).map_err(|e| format!("cannot inspect {}: {e}", path.display()))
        })
        .collect()
}

pub(super) fn fingerprint(kind: Kind, path: &Path) -> io::Result<Option<Fingerprint>> {
    #[cfg(not(windows))]
    if kind == Kind::LoginLink {
        return match fs::read_link(path) {
            Ok(target) => Ok(Some(Fingerprint {
                #[cfg(target_os = "linux")]
                link_parent: Some(fs::canonicalize(path.parent().expect("link has a parent"))?),
                ..Fingerprint::new(target, None)
            })),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        };
    }
    let target = match fs::canonicalize(path) {
        Ok(target) if target.is_file() => target,
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a regular file",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if kind == Kind::ClaudeBackup {
        // The existing backup can hold the user's original credentials.
        return Ok(Some(Fingerprint::new(target, None)));
    }
    let bytes = fs::read(&target)?;
    let fragment = match kind {
        Kind::TokenBlock => token_blocks(&bytes),
        Kind::ClaudeHooks => return Ok(claude_hooks(target, &bytes)),
        _ => Some(bytes),
    };
    Ok(fragment.map(|bytes| Fingerprint::new(target, Some(&bytes))))
}

impl Fingerprint {
    pub(super) fn new(target: PathBuf, contents: Option<&[u8]>) -> Self {
        Self {
            target,
            sha256: contents.map(sha256),
            #[cfg(target_os = "linux")]
            link_parent: None,
            hook_hashes: Vec::new(),
            #[cfg(windows)]
            hook_events: Vec::new(),
        }
    }

    pub(super) fn matches_entry(&self, current: &Self, _path: &Path) -> bool {
        #[cfg(target_os = "linux")]
        if let (None, Some(parent)) = (&self.link_parent, &current.link_parent) {
            // Older receipts recorded the link text only. A redirected
            // directory cannot prove ownership of the link at its new target.
            return self.target == current.target
                && self.sha256 == current.sha256
                && _path.parent() == Some(parent.as_path());
        }
        // Previous receipts store the aggregate SHA-256 but may omit the
        // individual hook hashes. Equality of the aggregate is still proof.
        let matches = self.target == current.target && self.sha256 == current.sha256;
        #[cfg(target_os = "linux")]
        let matches = matches && self.link_parent == current.link_parent;
        #[cfg(windows)]
        let matches = matches && self.hook_events == current.hook_events;
        matches
    }

    pub(super) fn unchanged_hooks<'a>(&'a self, current: &Self) -> Vec<&'a str> {
        if self.target != current.target {
            return Vec::new();
        }
        // A duplicate can come from the user, so its position does not prove
        // which copy was installed. Only remove uniquely matching entries.
        self.hook_hashes
            .iter()
            .filter(|hash| {
                self.hook_hashes.iter().filter(|old| old == hash).count() == 1
                    && current.hook_hashes.iter().filter(|new| new == hash).count() == 1
            })
            .map(String::as_str)
            .collect()
    }
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(super) fn hook_hash(
    event: &str,
    matcher: &serde_json::Value,
    hook: &serde_json::Value,
) -> String {
    sha256(&serde_json::to_vec(&(event, matcher, hook)).expect("hook serializes"))
}

fn token_blocks(bytes: &[u8]) -> Option<Vec<u8>> {
    let (text, _) = profile::decode(bytes).ok()?;
    let mut inside = false;
    let mut block = Vec::new();
    for line in text.lines() {
        inside |= line.trim() == profile::BLOCK_START;
        if inside {
            block.extend_from_slice(line.as_bytes());
            block.push(b'\n');
            inside = line.trim() != profile::BLOCK_END;
        }
    }
    (!block.is_empty()).then_some(block)
}

pub(super) fn claude_hooks(target: PathBuf, bytes: &[u8]) -> Option<Fingerprint> {
    let settings = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
    let mut hooks = Vec::new();
    for (event, groups) in settings.get("hooks")?.as_object()? {
        for group in groups.as_array().into_iter().flatten() {
            for hook in group["hooks"].as_array().into_iter().flatten() {
                if hook["url"].as_str().is_some_and(settings::is_traction_url) {
                    hooks.push((event, &group["matcher"], hook));
                }
            }
        }
    }
    if hooks.is_empty() {
        return None;
    }
    let bytes = serde_json::to_vec(&hooks).expect("hooks serialize");
    let fingerprint = Fingerprint {
        hook_hashes: hooks
            .iter()
            .map(|(event, matcher, hook)| hook_hash(event, matcher, hook))
            .collect(),
        ..Fingerprint::new(target, Some(&bytes))
    };
    #[cfg(windows)]
    let fingerprint = Fingerprint {
        hook_events: crate::claude_code::hook::Hook::ALL
            .into_iter()
            .filter(|hook| {
                hooks
                    .iter()
                    .any(|(event, _, _)| event.as_str() == hook.name())
            })
            .map(|hook| hook.name().to_owned())
            .collect(),
        ..fingerprint
    };
    Some(fingerprint)
}
