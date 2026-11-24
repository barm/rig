//! Evaluates a Pkl machine config into rig's IR by running the `pkl` CLI.
//!
//! The machine file amends `Machine.pkl`, whose `output` renders the flattened resource list as JSON, so a plain
//! `pkl eval` prints the IR. The binary is `$RIG_PKL` if set, else `pkl` on `PATH`.

use rig_model::Config;
use std::path::Path;
use std::process::Command;

pub fn pkl_binary() -> String {
    std::env::var("RIG_PKL").unwrap_or_else(|_| "pkl".to_string())
}

/// Evaluates `path` and parses the result.
pub fn evaluate(path: &Path) -> Result<Config, String> {
    let pkl = pkl_binary();
    let out = Command::new(&pkl).arg("eval").arg(path).output().map_err(|e| {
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
pub fn load(path: &Path) -> Result<Config, String> {
    if path.extension().is_some_and(|e| e == "json") {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::from_json(&text)
    } else {
        evaluate(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_a_missing_binary() {
        // SAFETY (edition 2024): tests in this crate do not read RIG_PKL concurrently except here.
        unsafe { std::env::set_var("RIG_PKL", "/nonexistent/pkl") };
        let err = evaluate(Path::new("x.pkl")).unwrap_err();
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
        let ids: Vec<String> = config.resources.iter().map(|r| r.id.clone()).collect();
        let expected: Vec<String> = std::fs::read_to_string(root.join("examples/studio.ids")).unwrap().lines().map(String::from).collect();
        assert_eq!(ids, expected);
        let dock = config.resources.iter().find(|r| r.id == "defaults:com.apple.dock:tilesize").unwrap();
        assert_eq!(dock.effects, ["restart:Dock"]);
    }
}
