//! Reading, applying and undoing each built-in action.

use crate::Env;
use crate::ledger::Prior;
use rig_model::{Action, Updates, Value};
use rig_prefs::Scope;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What is on the machine now, for one resource.
#[derive(Debug, Clone, PartialEq)]
pub enum Observed {
    Pref(Option<Value>),
    File(FileState),
    Link(LinkState),
    /// The app bundle at the action's path, if any.
    App(Option<rig_apps::Installed>),
    /// Whether the directory exists (`Err`: something else is at the path).
    Dir(DirState),
    /// The Dock's tile for the folder, if it has one.
    DockTile(Option<Value>),
    /// Whether the command's `check` passed.
    Check(bool),
}

#[derive(Debug, Clone, PartialEq)]
pub enum FileState {
    Missing,
    /// `content_matches`, current mode bits.
    Present {
        content_matches: bool,
        mode: u32,
    },
    NotAFile,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DirState {
    Missing,
    Present,
    NotADirectory,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LinkState {
    Missing,
    Link(String),
    NotALink,
}

pub fn observe(action: &Action, env: &Env) -> Result<Observed, String> {
    Ok(match action {
        Action::Defaults { domain, key, current_host, .. } => Observed::Pref(rig_prefs::read(domain, key, Scope { current_host: *current_host })),
        Action::File { path, content, .. } => {
            let p = env.expand(path);
            Observed::File(match std::fs::symlink_metadata(&p) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileState::Missing,
                Err(e) => return Err(format!("{}: {e}", p.display())),
                Ok(m) if !m.is_file() => FileState::NotAFile,
                Ok(m) => {
                    let current = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                    FileState::Present { content_matches: current == content.as_bytes(), mode: m.permissions().mode() & 0o7777 }
                }
            })
        }
        Action::Directory { path } => {
            let p = env.expand(path);
            Observed::Dir(match std::fs::metadata(&p) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => DirState::Missing,
                Err(e) => return Err(format!("{}: {e}", p.display())),
                Ok(m) if m.is_dir() => DirState::Present,
                Ok(_) => DirState::NotADirectory,
            })
        }
        Action::Symlink { path, .. } => {
            let p = env.expand(path);
            Observed::Link(match std::fs::symlink_metadata(&p) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => LinkState::Missing,
                Err(e) => return Err(format!("{}: {e}", p.display())),
                Ok(m) if m.file_type().is_symlink() => {
                    LinkState::Link(std::fs::read_link(&p).map_err(|e| format!("{}: {e}", p.display()))?.to_string_lossy().into_owned())
                }
                Ok(_) => LinkState::NotALink,
            })
        }
        Action::App { path, .. } => Observed::App(rig_apps::inspect(&env.expand(path))?),
        Action::DockFolder { path, domain, .. } => {
            let tiles = rig_dock::tiles(rig_prefs::read(domain, rig_dock::KEY, Scope::ANY_HOST).as_ref());
            Observed::DockTile(rig_dock::find(&tiles, &env.expand(path)).map(|i| tiles[i].clone()))
        }
        Action::Command { check, .. } => Observed::Check(run_shell(check, env, true)?),
    })
}

fn dock_settings(action: &Action) -> rig_dock::Settings {
    match action {
        Action::DockFolder { display_as, show_as, arrangement, .. } => {
            rig_dock::Settings { display_as: *display_as, show_as: *show_as, arrangement: *arrangement }
        }
        _ => unreachable!("dock_settings on a non-Dock action"),
    }
}

/// Reads the Dock's tiles, lets `edit` change them, and writes them back if it returns true.
fn edit_dock_tiles(domain: &str, edit: impl FnOnce(&mut Vec<Value>) -> bool) -> Result<(), String> {
    let mut tiles = rig_dock::tiles(rig_prefs::read(domain, rig_dock::KEY, Scope::ANY_HOST).as_ref());
    if edit(&mut tiles) {
        rig_prefs::write(domain, rig_dock::KEY, Some(&Value::Array(tiles)), Scope::ANY_HOST)?;
    }
    Ok(())
}

/// `Some(description)` if the action needs applying, `None` if the machine already matches.
pub fn diff(action: &Action, observed: &Observed, env: &Env) -> Result<Option<String>, String> {
    Ok(match (action, observed) {
        (Action::Defaults { value, expand_home, .. }, Observed::Pref(current)) => {
            let value = wanted_value(value, *expand_home, env);
            match current {
                Some(c) if c.matches(&value) => None,
                Some(c) => Some(format!("{c} → {value}")),
                None => Some(format!("(unset) → {value}")),
            }
        }
        (Action::Directory { path }, Observed::Dir(state)) => match state {
            DirState::Present => None,
            DirState::Missing => Some("create".into()),
            DirState::NotADirectory => return Err(format!("{} exists and is not a directory", env.expand(path).display())),
        },
        (Action::File { path, mode, .. }, Observed::File(state)) => {
            let want_mode = parse_mode(mode.as_deref())?;
            match state {
                FileState::Missing => Some("create".into()),
                FileState::NotAFile => return Err(format!("{} exists and is not a regular file", env.expand(path).display())),
                FileState::Present { content_matches: false, .. } => Some("replace contents (original backed up)".into()),
                FileState::Present { mode: m, .. } if want_mode.is_some_and(|w| w != *m) => Some(format!("mode {m:o} → {:o}", want_mode.unwrap())),
                FileState::Present { .. } => None,
            }
        }
        (Action::Symlink { path, target }, Observed::Link(state)) => {
            let target = env.expand(target).to_string_lossy().into_owned();
            match state {
                LinkState::Link(t) if *t == target => None,
                LinkState::Link(t) => Some(format!("{t} → {target}")),
                LinkState::Missing => Some(format!("link → {target}")),
                LinkState::NotALink => return Err(format!("{} exists and is not a symlink; move it away first", env.expand(path).display())),
            }
        }
        (Action::App { path, url, team_id, version, updates, .. }, Observed::App(installed)) => match installed {
            None => Some(format!("install {version} from {url}")),
            Some(i) if i.team_id.as_deref() != Some(team_id.as_str()) => {
                return Err(format!(
                    "{} is already there, signed by {}, not Team ID {team_id}; move it away first",
                    env.expand(path).display(),
                    i.team_id.as_deref().map(|t| format!("Team ID {t}")).unwrap_or_else(|| "no team".into())
                ));
            }
            Some(i) if i.version == *version => None,
            // Never back to an older version: the app updated itself past the config.
            Some(i) if *updates == Updates::SelfUpdate && rig_apps::is_older(&i.version, version) != Some(true) => None,
            Some(i) => Some(format!("version {} → {version} (old one to the Trash)", i.version)),
        },
        (Action::DockFolder { .. }, Observed::DockTile(tile)) => {
            let settings = dock_settings(action);
            match tile {
                None => Some(format!("add to the Dock ({})", rig_dock::describe(&settings))),
                Some(t) => {
                    let diffs = rig_dock::differences(t, &settings);
                    (!diffs.is_empty()).then(|| diffs.join(", "))
                }
            }
        }
        (Action::Command { apply, password, .. }, Observed::Check(passed)) => {
            (!passed).then(|| format!("run: {apply}{}", if *password { " (asks for your password)" } else { "" }))
        }
        _ => return Err("internal error: observation does not match the action".into()),
    })
}

/// Downloads, verifies and installs an app. Returns whether something was installed at the path before.
fn install_app(id: &str, action: &Action, env: &Env) -> Result<bool, String> {
    let Action::App { name, path, url, sha256, team_id, version, reopen, .. } = action else {
        return Err("internal error: not an app".into());
    };
    let dest = env.expand(path);
    let preexisting = std::fs::symlink_metadata(&dest).is_ok();
    if preexisting && !reopen && rig_apps::is_running(&dest) {
        return Err(format!("{name} is running; quit it and apply again"));
    }
    let archive = rig_apps::fetch(url, sha256, &env.state_dir.join("downloads"))?;
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    let unpacked = rig_apps::unpack(&archive, &env.state_dir.join("scratch").join(safe))?;
    let app = rig_apps::find_app(&unpacked.root, name)?;
    let found = rig_apps::inspect(&app)?.ok_or_else(|| format!("{} vanished", app.display()))?;
    if found.version != *version {
        return Err(format!("the download contains {name} {}, but the config says {version}", found.version));
    }
    rig_apps::verify(&app, team_id)?;
    if *reopen {
        rig_apps::install_and_reopen(&app, &dest, &env.home)?;
    } else {
        rig_apps::install(&app, &dest, &env.home)?;
    }
    Ok(preexisting)
}

/// Applies the action and returns the prior state for the ledger (callers keep an existing prior instead).
pub fn apply(id: &str, action: &Action, observed: &Observed, env: &Env) -> Result<Prior, String> {
    match (action, observed) {
        (Action::Defaults { domain, key, value, current_host, expand_home }, Observed::Pref(current)) => {
            let value = wanted_value(value, *expand_home, env);
            rig_prefs::write(domain, key, Some(&value), Scope { current_host: *current_host })?;
            Ok(Prior::Value { value: current.clone() })
        }
        (Action::File { path, content, mode }, Observed::File(state)) => {
            let p = env.expand(path);
            let backup = match state {
                FileState::Present { content_matches: false, .. } => Some(backup(&p, id, env)?),
                _ => None,
            };
            if let Some(dir) = p.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            let tmp = p.with_file_name(format!(".{}.rig-tmp", p.file_name().unwrap_or_default().to_string_lossy()));
            std::fs::write(&tmp, content).map_err(|e| format!("{}: {e}", tmp.display()))?;
            if let Some(m) = parse_mode(mode.as_deref())? {
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(m)).map_err(|e| format!("{}: {e}", tmp.display()))?;
            }
            std::fs::rename(&tmp, &p).map_err(|e| format!("{}: {e}", p.display()))?;
            let created = matches!(state, FileState::Missing);
            Ok(Prior::File { backup: if created { None } else { backup } })
        }
        (Action::Symlink { path, target }, Observed::Link(state)) => {
            let p = env.expand(path);
            if let Some(dir) = p.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            let old = match state {
                LinkState::Link(t) => {
                    std::fs::remove_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                    Some(t.clone())
                }
                _ => None,
            };
            std::os::unix::fs::symlink(env.expand(target), &p).map_err(|e| format!("{}: {e}", p.display()))?;
            Ok(Prior::Link { target: old })
        }
        (Action::Directory { path }, Observed::Dir(_)) => {
            let p = env.expand(path);
            std::fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            Ok(Prior::Nothing)
        }
        (Action::App { .. }, Observed::App(_)) => {
            let preexisting = install_app(id, action, env)?;
            Ok(Prior::App { preexisting })
        }
        (Action::DockFolder { path, domain, .. }, Observed::DockTile(_)) => {
            let folder = env.expand(path);
            std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
            let settings = dock_settings(action);
            let mut before = None;
            edit_dock_tiles(domain, |tiles| {
                match rig_dock::find(tiles, &folder) {
                    Some(i) => {
                        before = Some(tiles[i].clone());
                        tiles[i] = rig_dock::overlay(&tiles[i], &settings);
                    }
                    None => tiles.push(rig_dock::new_tile(&folder, &settings)),
                }
                true
            })?;
            Ok(Prior::DockTile { tile: before })
        }
        (Action::Command { apply, check, password, .. }, _) => {
            let input = if *password { Some(env.password.get()?) } else { None };
            if !run_shell_input(apply, env, false, input.as_deref())? {
                return Err(format!("command failed: {apply}"));
            }
            if !run_shell(check, env, true)? {
                return Err(format!("`{apply}` ran, but its check still fails: {check}"));
            }
            Ok(Prior::Nothing)
        }
        _ => Err("internal error: observation does not match the action".into()),
    }
}

/// Describes what removing a managed resource will do.
pub fn describe_removal(action: &Action, prior: &Prior, env: &Env) -> String {
    match (action, prior) {
        (Action::Defaults { .. }, Prior::Value { value: Some(v) }) => format!("restore {v}"),
        (Action::Defaults { .. }, Prior::Value { value: None }) => "delete key (was unset)".into(),
        (Action::File { .. }, Prior::File { backup: Some(_) }) => "restore the original file".into(),
        (Action::File { path, content, .. }, Prior::File { backup: None }) => {
            if std::fs::read(env.expand(path)).is_ok_and(|c| c == content.as_bytes()) {
                "delete (rig created it)".into()
            } else {
                "leave (changed since rig wrote it)".into()
            }
        }
        (Action::Directory { .. }, _) => "stop managing (the folder stays)".into(),
        (Action::Symlink { .. }, Prior::Link { target: Some(t) }) => format!("point back at {t}"),
        (Action::Symlink { .. }, Prior::Link { target: None }) => "delete link (rig created it)".into(),
        (Action::App { .. }, Prior::App { preexisting: false }) => "move to the Trash (rig installed it)".into(),
        (Action::App { .. }, Prior::App { preexisting: true }) => "leave installed (it was there before rig)".into(),
        (Action::DockFolder { .. }, Prior::DockTile { tile: None }) => "remove from the Dock (rig added it; the folder stays)".into(),
        (Action::DockFolder { .. }, Prior::DockTile { tile: Some(_) }) => "put back the tile's previous settings".into(),
        (Action::Command { undo: Some(u), password, .. }, _) => {
            format!("run: {u}{}", if *password { " (asks for your password)" } else { "" })
        }
        (Action::Command { undo: None, .. }, _) => "stop managing (no undo)".into(),
        _ => "stop managing".into(),
    }
}

/// Undoes a resource that left the config.
pub fn remove(action: &Action, prior: &Prior, env: &Env) -> Result<(), String> {
    match (action, prior) {
        (Action::Defaults { domain, key, current_host, .. }, Prior::Value { value }) => {
            rig_prefs::write(domain, key, value.as_ref(), Scope { current_host: *current_host })
        }
        (Action::File { path, .. }, Prior::File { backup: Some(b) }) => {
            let p = env.expand(path);
            std::fs::rename(b, &p).or_else(|_| std::fs::copy(b, &p).map(|_| ())).map_err(|e| format!("restoring {}: {e}", p.display()))
        }
        (Action::File { path, content, .. }, Prior::File { backup: None }) => {
            let p = env.expand(path);
            match std::fs::read(&p) {
                Ok(c) if c == content.as_bytes() => std::fs::remove_file(&p).map_err(|e| format!("{}: {e}", p.display())),
                _ => Ok(()),
            }
        }
        (Action::Symlink { path, target }, Prior::Link { target: old }) => {
            let p = env.expand(path);
            let ours = env.expand(target);
            match std::fs::read_link(&p) {
                Ok(t) if t == ours => {
                    std::fs::remove_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                    match old {
                        Some(o) => std::os::unix::fs::symlink(o, &p).map_err(|e| format!("{}: {e}", p.display())),
                        None => Ok(()),
                    }
                }
                _ => Ok(()),
            }
        }
        (Action::App { name, path, team_id, .. }, Prior::App { preexisting: false }) => {
            let p = env.expand(path);
            match rig_apps::inspect(&p)? {
                // Only what rig put there: same team. Anything else is left alone.
                Some(i) if i.team_id.as_deref() == Some(team_id.as_str()) => {
                    if rig_apps::is_running(&p) {
                        return Err(format!("{name} is running; quit it and apply again"));
                    }
                    rig_apps::trash(&p, &env.home).map(|_| ())
                }
                _ => Ok(()),
            }
        }
        (Action::DockFolder { path, domain, .. }, Prior::DockTile { tile }) => {
            let folder = env.expand(path);
            edit_dock_tiles(domain, |tiles| match (rig_dock::find(tiles, &folder), tile) {
                (Some(i), None) => {
                    tiles.remove(i);
                    true
                }
                (Some(i), Some(prior)) => {
                    tiles[i] = prior.clone();
                    true
                }
                // The user already took it out of the Dock: nothing to undo.
                (None, _) => false,
            })
        }
        (Action::Command { undo: Some(u), password, .. }, _) => {
            let input = if *password { Some(env.password.get()?) } else { None };
            if run_shell_input(u, env, false, input.as_deref())? { Ok(()) } else { Err(format!("undo failed: {u}")) }
        }
        _ => Ok(()),
    }
}

/// The value to write: with `expand_home`, a string starting with `~/` (or exactly `~`) becomes an absolute path.
fn wanted_value(value: &Value, expand_home: bool, env: &Env) -> Value {
    match value {
        Value::String(s) if expand_home && (s == "~" || s.starts_with("~/")) => Value::String(env.expand(s).to_string_lossy().into_owned()),
        v => v.clone(),
    }
}

fn parse_mode(mode: Option<&str>) -> Result<Option<u32>, String> {
    mode.map(|m| u32::from_str_radix(m, 8).ok().filter(|m| *m <= 0o7777).ok_or_else(|| format!("invalid file mode {m:?} (expected octal like \"644\")")))
        .transpose()
}

fn backup(path: &Path, id: &str, env: &Env) -> Result<PathBuf, String> {
    let dir = env.state_dir.join("backups");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let dest = dir.join(format!("{secs}-{safe}"));
    std::fs::copy(path, &dest).map_err(|e| format!("backing up {}: {e}", path.display()))?;
    Ok(dest)
}

/// Runs `sh -c script`; returns whether it exited 0. A check's output is hidden; an apply's is shown.
pub fn run_shell(script: &str, env: &Env, quiet: bool) -> Result<bool, String> {
    run_shell_input(script, env, quiet, None)
}

/// [run_shell], with `input` (plus a newline) on the script's stdin; without it, stdin is empty.
pub fn run_shell_input(script: &str, env: &Env, quiet: bool, input: Option<&str>) -> Result<bool, String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c").arg(script).env("HOME", &env.home);
    if quiet {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }
    // Scripts never read rig's own stdin: it may hold the y/N answer, and nobody types into it.
    let Some(input) = input else {
        cmd.stdin(Stdio::null());
        return cmd.status().map(|s| s.success()).map_err(|e| format!("could not run /bin/sh: {e}"));
    };
    cmd.stdin(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("could not run /bin/sh: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        // A script that exits without reading closes the pipe; that's not an error here.
        let _ = stdin.write_all(input.as_bytes()).and_then(|_| stdin.write_all(b"\n"));
    }
    child.wait().map(|s| s.success()).map_err(|e| format!("could not run /bin/sh: {e}"))
}
