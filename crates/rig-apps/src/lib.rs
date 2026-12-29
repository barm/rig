//! Installing a Mac app from a pinned download, without Homebrew.
//!
//! The download is checked against its sha256 before anything is opened, then the app inside is checked three
//! ways before it is copied into place: its code signature is valid (`codesign --verify --deep --strict`), it is
//! signed by the expected Team ID, and Gatekeeper accepts it (`spctl --assess`: Developer ID and notarized).
//! DMG and ZIP downloads are supported; a PKG needs root, which rig does not have.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// An app bundle on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    /// `CFBundleShortVersionString`, or `CFBundleVersion` when that is missing.
    pub version: String,
    pub bundle_id: Option<String>,
    /// The signing Team ID; `None` for unsigned or ad-hoc signed bundles.
    pub team_id: Option<String>,
}

/// Reads the bundle at `path`; `Ok(None)` if nothing is there.
pub fn inspect(path: &Path) -> Result<Option<Installed>, String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
        Ok(m) if !m.is_dir() => return Err(format!("{} exists and is not an app bundle", path.display())),
        Ok(_) => {}
    }
    let plist = path.join("Contents/Info.plist");
    if !plist.is_file() {
        return Err(format!("{} exists and is not an app bundle (no Contents/Info.plist)", path.display()));
    }
    let version = plist_string(&plist, "CFBundleShortVersionString")
        .or_else(|| plist_string(&plist, "CFBundleVersion"))
        .ok_or_else(|| format!("{}: no version in Info.plist", path.display()))?;
    Ok(Some(Installed { version, bundle_id: plist_string(&plist, "CFBundleIdentifier"), team_id: team_id(path) }))
}

fn plist_string(plist: &Path, key: &str) -> Option<String> {
    let out = Command::new("/usr/libexec/PlistBuddy").arg("-c").arg(format!("Print :{key}")).arg(plist).stderr(Stdio::null()).output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

/// The Team ID from the bundle's signature (`codesign -dv` prints it on stderr).
pub fn team_id(path: &Path) -> Option<String> {
    let out = Command::new("/usr/bin/codesign").arg("-dv").arg(path).output().ok()?;
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .find_map(|l| l.strip_prefix("TeamIdentifier="))
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != "not set")
        .map(str::to_string)
}

/// Lower-case hex sha256 of a file.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Downloads `url` into `cache_dir`, named by its checksum, and checks the checksum. A file already in the cache
/// is checked again and reused. Only https (and file, for tests) URLs are accepted.
pub fn fetch(url: &str, sha256: &str, cache_dir: &Path) -> Result<PathBuf, String> {
    let sha256 = sha256.to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("invalid sha256 {sha256:?}"));
    }
    if !(url.starts_with("https://") || url.starts_with("file://")) {
        return Err(format!("{url}: only https downloads are allowed"));
    }
    std::fs::create_dir_all(cache_dir).map_err(|e| format!("{}: {e}", cache_dir.display()))?;
    let ext = archive_ext(url);
    let dest = cache_dir.join(format!("{sha256}{ext}"));
    if dest.is_file() && sha256_file(&dest)? == sha256 {
        return Ok(dest);
    }
    let tmp = cache_dir.join(format!(".{sha256}.part"));
    let status = Command::new("/usr/bin/curl")
        .args(["--fail", "--location", "--silent", "--show-error", "--proto", "=https,file", "--proto-redir", "=https", "--output"])
        .arg(&tmp)
        .arg(url)
        .status()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if !status.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("download failed: {url}"));
    }
    let got = sha256_file(&tmp)?;
    if got != sha256 {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{url}: sha256 is {got}, expected {sha256}"));
    }
    std::fs::rename(&tmp, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(dest)
}

fn archive_ext(url: &str) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    if path.ends_with(".zip") {
        ".zip"
    } else if path.ends_with(".pkg") {
        ".pkg"
    } else {
        ".dmg"
    }
}

/// An unpacked download: the directory holding its contents, plus a mounted disk image to detach on drop.
#[derive(Debug)]
pub struct Unpacked {
    pub root: PathBuf,
    mount: Option<PathBuf>,
    scratch: PathBuf,
}

impl Drop for Unpacked {
    fn drop(&mut self) {
        if let Some(m) = &self.mount {
            let _ = Command::new("/usr/sbin/diskutil").args(["image", "detach"]).arg(m).stdout(Stdio::null()).stderr(Stdio::null()).status();
            let _ = Command::new("/usr/bin/hdiutil").arg("detach").arg(m).arg("-quiet").stderr(Stdio::null()).status();
        }
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

/// Opens a DMG (mounted read-only, hidden from Finder) or a ZIP (extracted with ditto) under `scratch`.
pub fn unpack(archive: &Path, scratch: &Path) -> Result<Unpacked, String> {
    let _ = std::fs::remove_dir_all(scratch);
    std::fs::create_dir_all(scratch).map_err(|e| format!("{}: {e}", scratch.display()))?;
    let mut magic = [0u8; 4];
    std::fs::File::open(archive).and_then(|mut f| f.read_exact(&mut magic)).map_err(|e| format!("{}: {e}", archive.display()))?;
    let name = archive.to_string_lossy().to_ascii_lowercase();
    if name.ends_with(".pkg") || &magic == b"xar!" {
        return Err("PKG installers need root, which rig does not have; use the app's DMG or ZIP download".into());
    }
    if &magic == b"PK\x03\x04" {
        let root = scratch.join("zip");
        run(Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(archive).arg(&root), "ditto")?;
        return Ok(Unpacked { root, mount: None, scratch: scratch.to_path_buf() });
    }
    let mount = scratch.join("mnt");
    std::fs::create_dir_all(&mount).map_err(|e| format!("{}: {e}", mount.display()))?;
    let attached = Command::new("/usr/sbin/diskutil")
        .args(["image", "attach", "--mountOptions", "nobrowse", "--readOnly", "--mountPoint"])
        .arg(&mount)
        .arg(archive)
        .stdout(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !attached {
        // Older macOS: hdiutil (deprecated in favour of `diskutil image` since 26).
        run(
            Command::new("/usr/bin/hdiutil").args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-quiet", "-mountpoint"]).arg(&mount).arg(archive),
            "hdiutil attach",
        )?;
    }
    Ok(Unpacked { root: mount.clone(), mount: Some(mount), scratch: scratch.to_path_buf() })
}

/// Whether version `a` is older than `b`, comparing dotted numbers (`1.9` < `1.10`, `2` = `2.0`). `None` if either has
/// anything else in it (`2.0b3`), since there is no telling how that app orders its versions.
pub fn is_older(a: &str, b: &str) -> Option<bool> {
    let parse = |v: &str| v.split('.').map(|n| n.parse::<u64>().ok()).collect::<Option<Vec<_>>>();
    let (mut a, mut b) = (parse(a)?, parse(b)?);
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    Some(a < b)
}

/// Finds `<name>.app` at the top of an unpacked download (or one level down, for ZIPs that wrap it in a folder).
pub fn find_app(root: &Path, name: &str) -> Result<PathBuf, String> {
    let want = format!("{name}.app");
    let direct = root.join(&want);
    if direct.is_dir() {
        return Ok(direct);
    }
    for entry in std::fs::read_dir(root).map_err(|e| format!("{}: {e}", root.display()))?.flatten() {
        let p = entry.path().join(&want);
        if entry.path().is_dir() && !entry.file_type().is_ok_and(|t| t.is_symlink()) && p.is_dir() {
            return Ok(p);
        }
    }
    Err(format!("the download has no {want}"))
}

/// Checks the bundle's signature, its Team ID and Gatekeeper's verdict.
pub fn verify(app: &Path, team_id_expected: &str) -> Result<(), String> {
    let out =
        Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(app).output().map_err(|e| format!("could not run codesign: {e}"))?;
    if !out.status.success() {
        return Err(format!("{}: invalid code signature: {}", app.display(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    match team_id(app) {
        Some(t) if t == team_id_expected => {}
        Some(t) => return Err(format!("{}: signed by Team ID {t}, expected {team_id_expected}", app.display())),
        None => return Err(format!("{}: has no Team ID (unsigned or ad-hoc signed), expected {team_id_expected}", app.display())),
    }
    let out = Command::new("/usr/sbin/spctl").args(["--assess", "--type", "execute"]).arg(app).output().map_err(|e| format!("could not run spctl: {e}"))?;
    if !out.status.success() {
        return Err(format!("{}: rejected by Gatekeeper: {}", app.display(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

/// Copies `app` to `dest` (via a temporary name beside it, so a half-copied bundle never sits at `dest`).
/// Whatever was at `dest` is moved to the Trash first.
pub fn install(app: &Path, dest: &Path, home: &Path) -> Result<(), String> {
    let parent = dest.parent().ok_or_else(|| format!("{}: no parent directory", dest.display()))?;
    let tmp = parent.join(format!(".{}.rig-tmp", dest.file_name().unwrap_or_default().to_string_lossy()));
    let _ = std::fs::remove_dir_all(&tmp);
    run(Command::new("/usr/bin/ditto").arg(app).arg(&tmp), "ditto")?;
    if std::fs::symlink_metadata(dest).is_ok()
        && let Err(e) = trash(dest, home)
    {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, dest).map_err(|e| format!("{}: {e}", dest.display()))
}

/// Moves `path` into `~/.Trash`, under a new name if the Trash already holds one. Returns where it went.
pub fn trash(path: &Path, home: &Path) -> Result<PathBuf, String> {
    let bin = home.join(".Trash");
    std::fs::create_dir_all(&bin).map_err(|e| format!("{}: {e}", bin.display()))?;
    let name = path.file_name().ok_or_else(|| format!("{}: no file name", path.display()))?.to_string_lossy().into_owned();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) => (s.to_string(), format!(".{e}")),
        None => (name.clone(), String::new()),
    };
    let mut dest = bin.join(&name);
    let mut n = 1;
    while std::fs::symlink_metadata(&dest).is_ok() {
        n += 1;
        dest = bin.join(format!("{stem} {n}{ext}"));
    }
    std::fs::rename(path, &dest).map_err(|e| format!("moving {} to the Trash: {e}", path.display()))?;
    Ok(dest)
}

/// Whether a process is running from inside the bundle at `path`.
pub fn is_running(path: &Path) -> bool {
    Command::new("/usr/bin/pgrep").arg("-f").arg(process_pattern(path)).stdout(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Quits the app at `path` and opens it again in the background, so it rereads its settings. `Ok(false)` if it was
/// not running, in which case it stays closed. An app that has not quit after ten seconds is left alone.
pub fn relaunch(path: &Path) -> Result<bool, String> {
    if !quit(path)? {
        return Ok(false);
    }
    open(path)?;
    Ok(true)
}

/// Like [install], for an app that may be running: quits it first and opens the new one after. An app that was closed
/// stays closed. If installing fails, whatever is still at `dest` is opened again.
pub fn install_and_reopen(app: &Path, dest: &Path, home: &Path) -> Result<(), String> {
    let was_running = quit(dest)?;
    let installed = install(app, dest, home);
    let opened = if was_running { open(dest) } else { Ok(()) };
    installed.and(opened)
}

/// Quits the app at `path` and waits until it is gone. `Ok(false)` if it was not running.
///
/// Uses SIGTERM: a quit Apple event would need the user's permission to control the app.
fn quit(path: &Path) -> Result<bool, String> {
    if !is_running(path) {
        return Ok(false);
    }
    // Exits 1 when the app quit in the meantime, which is fine.
    let _ = Command::new("/usr/bin/pkill").arg("-f").arg(process_pattern(path)).status();
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_running(path) {
        if Instant::now() > deadline {
            return Err(format!("{} did not quit; quit and reopen it yourself", path.display()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(true)
}

/// Opens the app at `path` in the background, just after it quit.
fn open(path: &Path) -> Result<(), String> {
    // Launch Services can lag behind the process exiting: until it catches up, `open` fails (error -600) or
    // succeeds without starting anything. Keep trying until the app is really running.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let opened = run(Command::new("/usr/bin/open").arg("-g").arg(path), "open");
        for _ in 0..10 {
            if opened.is_err() || is_running(path) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if is_running(path) {
            return Ok(());
        }
        if Instant::now() > deadline {
            let why = opened.err().unwrap_or_else(|| "it did not start".into());
            return Err(format!("{} quit but did not reopen ({why}); open it yourself", path.display()));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Matches the command line of every process started from inside the bundle, for `pgrep -f`.
fn process_pattern(path: &Path) -> String {
    format!("^{}/Contents/", regex_escape(&path.to_string_lossy()))
}

fn regex_escape(s: &str) -> String {
    s.chars().flat_map(|c| if "\\.+*?()|[]{}^$".contains(c) { vec!['\\', c] } else { vec![c] }).collect()
}

fn run(cmd: &mut Command, what: &str) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("could not run {what}: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(format!("{what} failed: {}", String::from_utf8_lossy(&out.stderr).trim())) }
}

#[cfg(test)]
mod tests;
