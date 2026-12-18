//! Folder tiles in the Dock (`persistent-others` in `com.apple.dock`), as plain [Value]s.
//!
//! The Dock rewrites its tiles freely: it adds a GUID, a bookmark (`book`), modification dates and more. So tiles
//! are matched by the folder they point at, and only the keys rig sets are compared or overwritten; everything
//! else the Dock stored is kept.

use rig_model::{DockDisplay, DockSort, DockView, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// The preference key holding the Dock's right-hand tiles (folders, stacks).
pub const KEY: &str = "persistent-others";

/// The settings rig manages on a folder tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub display_as: DockDisplay,
    pub show_as: DockView,
    pub arrangement: DockSort,
}

impl Settings {
    /// `(tile-data key, value, label)` for each managed setting.
    fn fields(&self) -> [(&'static str, i64, &'static str); 3] {
        let display = match self.display_as {
            DockDisplay::Stack => (0, "stack"),
            DockDisplay::Folder => (1, "folder"),
        };
        let view = match self.show_as {
            DockView::Auto => (0, "auto"),
            DockView::Fan => (1, "fan"),
            DockView::Grid => (2, "grid"),
            DockView::List => (3, "list"),
        };
        let sort = match self.arrangement {
            DockSort::Name => (1, "name"),
            DockSort::DateAdded => (2, "dateAdded"),
            DockSort::DateModified => (3, "dateModified"),
            DockSort::DateCreated => (4, "dateCreated"),
            DockSort::Kind => (5, "kind"),
        };
        [("displayas", display.0, display.1), ("showas", view.0, view.1), ("arrangement", sort.0, sort.1)]
    }
}

/// The tiles in a `persistent-others` value (an unset or non-array value counts as none).
pub fn tiles(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(a)) => a.clone(),
        _ => Vec::new(),
    }
}

/// Index of the tile for `folder` (an absolute path), if the Dock has one.
pub fn find(tiles: &[Value], folder: &Path) -> Option<usize> {
    let want = normalize(&folder.to_string_lossy());
    tiles.iter().position(|t| tile_path(t).is_some_and(|p| p == want))
}

/// The folder a tile points at, as an absolute path without a trailing slash.
pub fn tile_path(tile: &Value) -> Option<String> {
    let file_data = get(get(tile, "tile-data")?, "file-data")?;
    let Value::String(s) = get(file_data, "_CFURLString")? else { return None };
    match s.strip_prefix("file://") {
        // `file://localhost/...` is valid too.
        Some(rest) => Some(normalize(&percent_decode(rest.strip_prefix("localhost").unwrap_or(rest)))),
        None => Some(normalize(s)),
    }
}

/// A new folder tile, as the Dock writes one (it fills in the rest on its next start).
pub fn new_tile(folder: &Path, settings: &Settings) -> Value {
    let label = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
    let mut data = BTreeMap::from([
        (
            "file-data".to_string(),
            Value::Dict(BTreeMap::from([("_CFURLString".to_string(), Value::String(file_url(folder))), ("_CFURLStringType".to_string(), Value::Int(15))])),
        ),
        ("file-label".to_string(), Value::String(label)),
        ("file-type".to_string(), Value::Int(2)),
    ]);
    for (k, v, _) in settings.fields() {
        data.insert(k.to_string(), Value::Int(v));
    }
    Value::Dict(BTreeMap::from([("tile-data".to_string(), Value::Dict(data)), ("tile-type".to_string(), Value::String("directory-tile".into()))]))
}

/// `tile` with rig's settings written over it; every other key is kept.
pub fn overlay(tile: &Value, settings: &Settings) -> Value {
    let mut tile = match tile {
        Value::Dict(d) => d.clone(),
        _ => BTreeMap::new(),
    };
    let mut data = match tile.get("tile-data") {
        Some(Value::Dict(d)) => d.clone(),
        _ => BTreeMap::new(),
    };
    for (k, v, _) in settings.fields() {
        data.insert(k.to_string(), Value::Int(v));
    }
    tile.insert("tile-data".into(), Value::Dict(data));
    Value::Dict(tile)
}

/// What differs between a tile and rig's settings, e.g. `["showas fan → grid"]`. Empty when it matches.
pub fn differences(tile: &Value, settings: &Settings) -> Vec<String> {
    let data = get(tile, "tile-data");
    settings
        .fields()
        .into_iter()
        .filter_map(|(k, want, label)| {
            let have = data.and_then(|d| get(d, k));
            match have {
                Some(v) if v.matches(&Value::Int(want)) => None,
                Some(v) => Some(format!("{k} {v} → {label}")),
                None => Some(format!("{k} (unset) → {label}")),
            }
        })
        .collect()
}

/// A short description of the settings, e.g. `stack, fan, sorted by dateAdded`.
pub fn describe(settings: &Settings) -> String {
    let [(_, _, display), (_, _, view), (_, _, sort)] = settings.fields();
    format!("{display}, {view}, sorted by {sort}")
}

/// `file:///abs/path/`, percent-encoded the way the Dock writes it.
pub fn file_url(folder: &Path) -> String {
    let path = folder.to_string_lossy();
    let path = path.trim_end_matches('/');
    format!("file://{}/", percent_encode(path))
}

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Dict(d) => d.get(key),
        _ => None,
    }
}

fn normalize(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() { "/".into() } else { trimmed.to_string() }
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let keep = b.is_ascii_alphanumeric() || b"-._~/!$&'()*+,;=:@".contains(&b);
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
        {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests;
