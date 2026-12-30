//! Evaluates a Pkl machine config into rig's IR by running the `pkl` CLI.
//!
//! The machine file amends `Machine.pkl`, whose `output` renders the flattened resource list as JSON, so a plain
//! `pkl eval` prints the IR. The binary is `$RIG_PKL` if set, else `pkl` on `PATH`.
//!
//! rig carries its Pkl library ([LIBRARY]) and unpacks it into a module path, so configs import it as
//! `modulepath:/rig/...` with nothing else installed.

use rig_model::Config;
use std::path::{Path, PathBuf};
use std::process::Command;

/// rig's Pkl library, as `(path under the module path, contents)`.
pub const LIBRARY: &[(&str, &str)] = &[
    ("rig/PklProject", include_str!("../../../pkl/PklProject")),
    ("rig/Resource.pkl", include_str!("../../../pkl/Resource.pkl")),
    ("rig/Machine.pkl", include_str!("../../../pkl/Machine.pkl")),
    ("rig/macos/dock.pkl", include_str!("../../../pkl/macos/dock.pkl")),
    ("rig/macos/finder.pkl", include_str!("../../../pkl/macos/finder.pkl")),
    ("rig/macos/input.pkl", include_str!("../../../pkl/macos/input.pkl")),
    ("rig/macos/keyboard.pkl", include_str!("../../../pkl/macos/keyboard.pkl")),
    ("rig/macos/screenshots.pkl", include_str!("../../../pkl/macos/screenshots.pkl")),
    ("rig/apps/rectangle.pkl", include_str!("../../../pkl/apps/rectangle.pkl")),
    ("rig/shell.pkl", include_str!("../../../pkl/shell.pkl")),
    ("rig/macos/lockAtLogin.pkl", include_str!("../../../pkl/macos/lockAtLogin.pkl")),
    ("rig/macos/loginItem.pkl", include_str!("../../../pkl/macos/loginItem.pkl")),
    ("rig/macos/menuBarHostname.pkl", include_str!("../../../pkl/macos/menuBarHostname.pkl")),
    ("rig/macos/wallpaper.pkl", include_str!("../../../pkl/macos/wallpaper.pkl")),
    ("rig/apps/antigravity.pkl", include_str!("../../../pkl/apps/antigravity.pkl")),
    ("rig/apps/unnaturalScrollWheels.pkl", include_str!("../../../pkl/apps/unnaturalScrollWheels.pkl")),
    ("rig/apps/vicinae.pkl", include_str!("../../../pkl/apps/vicinae.pkl")),
];

/// Writes [LIBRARY] under `<state_dir>/pkl` (only files that differ) and returns that module path root. Files
/// that are no longer part of the library are removed, so an upgrade never leaves stale modules behind.
pub fn install_library(state_dir: &Path) -> Result<PathBuf, String> {
    let root = state_dir.join("pkl");
    for (rel, content) in LIBRARY {
        let path = root.join(rel);
        if std::fs::read_to_string(&path).is_ok_and(|c| c == *content) {
            continue;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&path, content).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let wanted: Vec<PathBuf> = LIBRARY.iter().map(|(rel, _)| root.join(rel)).collect();
    for path in files_under(&root.join("rig")) {
        if !wanted.contains(&path) {
            let _ = std::fs::remove_file(&path);
        }
    }
    Ok(root)
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() { out.extend(files_under(&p)) } else { out.push(p) }
        }
    }
    out
}

pub fn pkl_binary() -> String {
    std::env::var("RIG_PKL").unwrap_or_else(|_| "pkl".to_string())
}

/// Evaluates `path` and parses the result. `module_path` is where `modulepath:/` imports resolve.
pub fn evaluate(path: &Path, module_path: Option<&Path>) -> Result<Config, String> {
    let pkl = pkl_binary();
    let mut cmd = Command::new(&pkl);
    cmd.arg("eval");
    if let Some(mp) = module_path {
        cmd.arg("--module-path").arg(mp);
    }
    let out = cmd.arg(path).output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("could not find `{pkl}`; install the Pkl CLI (https://pkl-lang.org) or set RIG_PKL")
        } else {
            format!("could not run {pkl}: {e}")
        }
    })?;
    if !out.status.success() {
        return Err(format!("pkl failed to evaluate {}:\n{}", path.display(), String::from_utf8_lossy(&out.stderr).trim_end()));
    }
    let text = String::from_utf8(out.stdout).map_err(|_| "pkl output is not UTF-8".to_string())?;
    Config::from_json(&text)
}

/// Reads an IR file directly (`.json`), or evaluates a Pkl file.
pub fn load(path: &Path, module_path: Option<&Path>) -> Result<Config, String> {
    if path.extension().is_some_and(|e| e == "json") {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::from_json(&text)
    } else {
        evaluate(path, module_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_a_missing_binary() {
        // SAFETY (edition 2024): tests in this crate do not read RIG_PKL concurrently except here.
        unsafe { std::env::set_var("RIG_PKL", "/nonexistent/pkl") };
        let err = evaluate(Path::new("x.pkl"), None).unwrap_err();
        assert!(err.contains("could not find"), "{err}");
    }
}

/// Evaluates the repo's example config when a `pkl` binary is available (skipped otherwise), checking that the
/// Pkl library flattens to the expected built-in actions.
#[cfg(test)]
mod example {
    use std::path::PathBuf;

    #[test]
    fn example_config_flattens() {
        let pkl = std::env::var("RIG_TEST_PKL").unwrap_or_else(|_| "pkl".into());
        if std::process::Command::new(&pkl).arg("--version").output().is_err() {
            eprintln!("skipping: no pkl binary (set RIG_TEST_PKL)");
            return;
        }
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = std::process::Command::new(&pkl).arg("eval").arg(root.join("examples/studio.pkl")).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let config = rig_model::Config::from_json(&String::from_utf8(out.stdout).unwrap()).unwrap();
        check(&config, &root);
    }

    /// The embedded library, unpacked to a module path, evaluates the same config written with `modulepath:` imports.
    #[test]
    fn embedded_library_evaluates() {
        let pkl = std::env::var("RIG_TEST_PKL").unwrap_or_else(|_| "pkl".into());
        if std::process::Command::new(&pkl).arg("--version").output().is_err() {
            eprintln!("skipping: no pkl binary (set RIG_TEST_PKL)");
            return;
        }
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let tmp = std::env::temp_dir().join(format!("rig-eval-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        // A stale file from an older version is removed.
        std::fs::create_dir_all(tmp.join("pkl/rig/macos")).unwrap();
        std::fs::write(tmp.join("pkl/rig/macos/old.pkl"), "x").unwrap();
        let mp = super::install_library(&tmp).unwrap();
        assert!(!mp.join("rig/macos/old.pkl").exists());
        let example = std::fs::read_to_string(root.join("examples/studio.pkl")).unwrap();
        let config_path = tmp.join("machine.pkl");
        std::fs::write(&config_path, example.replace("\"../pkl/", "\"modulepath:/rig/")).unwrap();
        let config = {
            let out = std::process::Command::new(&pkl).arg("eval").arg("--module-path").arg(&mp).arg(&config_path).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            rig_model::Config::from_json(&String::from_utf8(out.stdout).unwrap()).unwrap()
        };
        check(&config, &root);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Every file in pkl/ is embedded.
    #[test]
    fn library_is_complete() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../pkl");
        let mut on_disk: Vec<String> = super::files_under(&root).iter().map(|p| format!("rig/{}", p.strip_prefix(&root).unwrap().display())).collect();
        on_disk.sort();
        let mut embedded: Vec<String> = super::LIBRARY.iter().map(|(p, _)| p.to_string()).collect();
        embedded.sort();
        assert_eq!(on_disk, embedded, "add new pkl/ files to rig_eval::LIBRARY");
    }

    fn check(config: &rig_model::Config, root: &std::path::Path) {
        let ids: Vec<String> = config.resources.iter().map(|r| r.id.clone()).collect();
        let expected: Vec<String> = std::fs::read_to_string(root.join("examples/studio.ids")).unwrap().lines().map(String::from).collect();
        assert_eq!(ids, expected);
        let dock = config.resources.iter().find(|r| r.id == "defaults:com.apple.dock:tilesize").unwrap();
        assert_eq!(dock.effects, ["restart:Dock"]);
    }
}
