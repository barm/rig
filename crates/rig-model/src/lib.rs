//! rig's intermediate representation: the flat list of built-in actions a machine config evaluates to.
//!
//! Pkl's `Machine.pkl` renders this as JSON (`{"resources": [...]}`); everything downstream works on these types.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

mod value;
pub use value::Value;

/// A whole evaluated machine config.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    pub resources: Vec<Resource>,
}

impl Config {
    pub fn from_json(text: &str) -> Result<Config, String> {
        let config: Config = serde_json::from_str(text).map_err(|e| format!("invalid rig IR: {e}"))?;
        config.validate()?;
        Ok(config)
    }

    /// Ids are unique, dependencies exist, effects are known.
    pub fn validate(&self) -> Result<(), String> {
        let mut seen = BTreeMap::new();
        for r in &self.resources {
            if r.id.is_empty() {
                return Err(format!("resource of kind {} has an empty id", r.action.kind()));
            }
            if let Some(prev) = seen.insert(r.id.as_str(), r)
                && prev.action != r.action
            {
                return Err(format!("two different resources share the id {:?}", r.id));
            }
            for e in &r.effects {
                Effect::parse(e).map_err(|err| format!("{}: {err}", r.id))?;
            }
        }
        for r in &self.resources {
            for d in &r.depends_on {
                if !seen.contains_key(d.as_str()) {
                    return Err(format!("{} depends on {d:?}, which is not in the config", r.id));
                }
            }
        }
        Ok(())
    }
}

/// One built-in action plus what every resource has: an id, follow-up effects and dependencies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    pub id: String,
    #[serde(default)]
    pub effects: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Action {
    /// One preference key, written through CFPreferences.
    #[serde(rename_all = "camelCase")]
    Defaults {
        domain: String,
        key: String,
        #[serde(with = "value::json")]
        value: Value,
        /// `-currentHost` scope (ByHost preferences).
        #[serde(default)]
        current_host: bool,
        /// A string value starting with `~/` is written as an absolute path (for keys that don't expand `~`).
        #[serde(default, skip_serializing_if = "is_false")]
        expand_home: bool,
    },
    /// A whole file. `~/` is expanded.
    File {
        path: String,
        content: String,
        /// Octal permission bits, e.g. `"644"`.
        #[serde(default)]
        mode: Option<String>,
    },
    /// A directory that must exist (created with its parents if missing; never deleted). `~/` is expanded.
    Directory { path: String },
    /// A symbolic link at `path` pointing to `target`.
    Symlink { path: String, target: String },
    /// A Mac app from a pinned download (DMG or ZIP), verified by checksum, signature, Team ID and Gatekeeper.
    #[serde(rename_all = "camelCase")]
    App {
        /// The bundle name without `.app`, e.g. `Rectangle`.
        name: String,
        /// Where it is installed, e.g. `/Applications/Rectangle.app`.
        path: String,
        url: String,
        sha256: String,
        team_id: String,
        /// The version the download contains.
        version: String,
        #[serde(default)]
        updates: Updates,
        /// Quit the app and open it again when replacing it while it runs; otherwise the apply stops and asks.
        #[serde(default)]
        reopen: bool,
    },
    /// A folder pinned in the Dock (next to Downloads), merged into `persistent-others` without touching other
    /// tiles. `~/` is expanded; the folder is created if missing.
    #[serde(rename_all = "camelCase")]
    DockFolder {
        path: String,
        #[serde(default)]
        display_as: DockDisplay,
        #[serde(default)]
        show_as: DockView,
        #[serde(default)]
        arrangement: DockSort,
        /// The preference domain holding the Dock's tiles; only tests change it.
        #[serde(default = "dock_domain", skip_serializing_if = "is_dock_domain")]
        domain: String,
    },
    /// Escape hatch: `check` exits 0 when already done; `apply` makes it so; `undo` runs on removal.
    /// With `password`, `apply` and `undo` get the account password on stdin (asked once per run).
    Command {
        check: String,
        apply: String,
        #[serde(default)]
        undo: Option<String>,
        #[serde(default)]
        password: bool,
    },
}

impl Action {
    pub fn kind(&self) -> &'static str {
        match self {
            Action::Defaults { .. } => "defaults",
            Action::File { .. } => "file",
            Action::Directory { .. } => "directory",
            Action::Symlink { .. } => "symlink",
            Action::App { .. } => "app",
            Action::DockFolder { .. } => "dock-folder",
            Action::Command { .. } => "command",
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// The Dock's own preference domain.
pub const DOCK_DOMAIN: &str = "com.apple.dock";

fn dock_domain() -> String {
    DOCK_DOMAIN.to_string()
}

fn is_dock_domain(d: &str) -> bool {
    d == DOCK_DOMAIN
}

/// How a Dock folder's icon looks: a stack of its contents, or the folder icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DockDisplay {
    #[default]
    Stack,
    Folder,
}

/// How a Dock folder opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DockView {
    #[default]
    Auto,
    Fan,
    Grid,
    List,
}

/// How a Dock folder sorts its contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DockSort {
    Name,
    #[default]
    DateAdded,
    DateModified,
    DateCreated,
    Kind,
}

/// Who moves an installed app to a new version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Updates {
    /// The app updates itself, so the pinned version is a minimum: rig replaces an older one and leaves a newer one.
    #[default]
    #[serde(rename = "self")]
    SelfUpdate,
    /// rig keeps exactly the pinned version, replacing any other.
    Pinned,
}

/// A follow-up step, run once after apply when any resource asking for it changed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Effect {
    /// `killall <process>` so it rereads its preferences (Dock, Finder, SystemUIServer, ...).
    Restart(String),
    /// Quit `/Applications/<name>.app` and open it again, for apps that read their settings at launch and that macOS
    /// does not reopen by itself. Does nothing when the app is not running.
    Relaunch(String),
    /// `activateSettings -u`: input-device preferences take effect without logging out.
    ActivateSettings,
    /// Tell the user a logout is needed.
    Logout,
}

impl Effect {
    pub fn parse(s: &str) -> Result<Effect, String> {
        match s {
            "activate-settings" => Ok(Effect::ActivateSettings),
            "logout" => Ok(Effect::Logout),
            _ => match s.split_once(':') {
                Some(("restart", p)) if is_plain_name(p) => Ok(Effect::Restart(p.to_string())),
                Some(("relaunch", p)) if is_plain_name(p) => Ok(Effect::Relaunch(p.to_string())),
                _ => Err(format!("unknown effect {s:?} (expected restart:<Process>, relaunch:<App>, activate-settings or logout)")),
            },
        }
    }
}

fn is_plain_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_'))
}

impl fmt::Display for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Effect::Restart(p) => write!(f, "restart {p}"),
            Effect::Relaunch(p) => write!(f, "relaunch {p} if it is running"),
            Effect::ActivateSettings => write!(f, "activate input settings"),
            Effect::Logout => write!(f, "log out to finish"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ir() {
        let c = Config::from_json(
            r#"{"resources":[
              {"kind":"defaults","id":"defaults:com.apple.dock:autohide","domain":"com.apple.dock","key":"autohide","value":true,"effects":["restart:Dock"]},
              {"kind":"defaults","id":"d2","domain":"NSGlobalDomain","key":"com.apple.trackpad.scaling","value":2.5,"currentHost":false},
              {"kind":"file","id":"file:~/x","path":"~/x","content":"hi","dependsOn":["d2"]},
              {"kind":"symlink","id":"l","path":"~/a","target":"~/b"},
              {"kind":"command","id":"c","check":"true","apply":"true"},
              {"kind":"app","id":"app:Rectangle","name":"Rectangle","path":"/Applications/Rectangle.app","url":"https://x/R.dmg","sha256":"ab","teamId":"XSYZ3E4B7D","version":"2.0.5","updates":"pinned"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(c.resources.len(), 6);
        assert!(matches!(&c.resources[5].action, Action::App { team_id, updates: Updates::Pinned, .. } if team_id == "XSYZ3E4B7D"));
        let no_updates = r#"{"resources":[{"kind":"app","id":"a","name":"R","path":"/A/R.app","url":"u","sha256":"s","teamId":"t","version":"1"}]}"#;
        assert!(matches!(&Config::from_json(no_updates).unwrap().resources[0].action, Action::App { updates: Updates::SelfUpdate, .. }));
        assert_eq!(
            c.resources[1].action,
            Action::Defaults {
                domain: "NSGlobalDomain".into(),
                key: "com.apple.trackpad.scaling".into(),
                value: Value::Float(2.5),
                current_host: false,
                expand_home: false
            }
        );
        assert_eq!(c.resources[2].depends_on, vec!["d2"]);
    }

    #[test]
    fn rejects_bad_configs() {
        assert!(Config::from_json(r#"{"resources":[{"kind":"command","id":"c","check":"true","apply":"true","effects":["reboot"]}]}"#).is_err());
        assert!(Config::from_json(r#"{"resources":[{"kind":"command","id":"c","check":"true","apply":"true","dependsOn":["x"]}]}"#).is_err());
        assert!(Config::from_json(r#"{"resources":[{"kind":"nope","id":"c"}]}"#).is_err());
        assert!(
            Config::from_json(r#"{"resources":[{"kind":"command","id":"c","check":"a","apply":"b"},{"kind":"command","id":"c","check":"x","apply":"y"}]}"#)
                .is_err()
        );
        // The same resource twice (two composites sharing a child) is fine.
        assert!(
            Config::from_json(r#"{"resources":[{"kind":"command","id":"c","check":"a","apply":"b"},{"kind":"command","id":"c","check":"a","apply":"b"}]}"#)
                .is_ok()
        );
        assert!(Effect::parse("restart:Dock; rm -rf /").is_err());
        assert!(Effect::parse("relaunch:").is_err());
        assert!(Effect::parse("relaunch:../Evil").is_err());
        assert_eq!(Effect::parse("relaunch:Some App"), Ok(Effect::Relaunch("Some App".into())));
    }
}
