//! What rig manages and what was there before, so removing a resource from the config can undo it.

use rig_model::{Action, Value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Ledger {
    pub version: u32,
    pub entries: BTreeMap<String, Entry>,
}

/// The resource as last applied, plus the state before rig first touched it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub action: Action,
    #[serde(default)]
    pub effects: Vec<String>,
    pub prior: Prior,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Prior {
    /// The preference value before rig set it (`None`: unset).
    Value { value: Option<Value> },
    /// A file: `None` if rig created it, else where the original was backed up.
    File { backup: Option<PathBuf> },
    /// A symlink: `None` if rig created it, else the link's previous target.
    Link { target: Option<String> },
    /// An app: whether it was installed before rig managed it (then removal leaves it).
    App { preexisting: bool },
    /// A Dock folder: the tile before rig changed it (`None`: rig added it).
    DockTile { tile: Option<Value> },
    /// Commands keep nothing; removal runs their `undo`.
    Nothing,
}

impl Ledger {
    pub fn path(state_dir: &Path) -> PathBuf {
        state_dir.join("ledger.json")
    }

    pub fn load(state_dir: &Path) -> Result<Ledger, String> {
        let path = Self::path(state_dir);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Ledger { version: 1, entries: BTreeMap::new() }),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Written atomically (temp file + rename) after every step, so a crash mid-apply loses nothing.
    pub fn save(&self, state_dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(state_dir).map_err(|e| format!("{}: {e}", state_dir.display()))?;
        let path = Self::path(state_dir);
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, text + "\n").and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| format!("{}: {e}", path.display()))
    }
}
