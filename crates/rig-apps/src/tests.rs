//! Uses a fake, ad-hoc signed app in a temp dir; never touches /Applications or the real Trash.

use super::*;

struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("rig-apps-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `<dir>/Fake.app`, version `version`, ad-hoc signed.
fn fake_app(dir: &Path, version: &str) -> PathBuf {
    let app = dir.join("Fake.app");
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    std::fs::write(
        app.join("Contents/Info.plist"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.rig.test.fake</string>
<key>CFBundleExecutable</key><string>Fake</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
</dict></plist>"#
        ),
    )
    .unwrap();
    let exe = app.join("Contents/MacOS/Fake");
    std::fs::copy("/usr/bin/true", &exe).unwrap();
    assert!(Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(&app).status().unwrap().success());
    app
}

#[test]
fn inspects_a_bundle() {
    let t = Tmp::new("inspect");
    assert_eq!(inspect(&t.0.join("Missing.app")).unwrap(), None);
    let app = fake_app(&t.0, "1.2.3");
    let got = inspect(&app).unwrap().unwrap();
    assert_eq!(got.version, "1.2.3");
    assert_eq!(got.bundle_id.as_deref(), Some("dev.rig.test.fake"));
    assert_eq!(got.team_id, None, "ad-hoc signatures have no Team ID");
    std::fs::write(t.0.join("NotAnApp.app"), "x").unwrap();
    assert!(inspect(&t.0.join("NotAnApp.app")).is_err());
}

#[test]
fn fetches_and_checks_the_checksum() {
    let t = Tmp::new("fetch");
    let src = t.0.join("payload.zip");
    std::fs::write(&src, b"hello").unwrap();
    let sum = sha256_file(&src).unwrap();
    assert_eq!(sum, "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824");
    let url = format!("file://{}", src.display());
    let cache = t.0.join("cache");
    let got = fetch(&url, &sum, &cache).unwrap();
    assert_eq!(got, cache.join(format!("{sum}.zip")));
    // Cached: works without the source.
    std::fs::remove_file(&src).unwrap();
    assert_eq!(fetch(&url, &sum.to_uppercase(), &cache).unwrap(), got);

    std::fs::write(&src, b"tampered").unwrap();
    let bad = "0".repeat(64);
    let err = fetch(&url, &bad, &cache).unwrap_err();
    assert!(err.contains("sha256 is"), "{err}");
    assert!(!cache.join(format!("{bad}.zip")).exists() && !cache.join(format!(".{bad}.part")).exists());
    assert!(fetch("http://example.com/x.dmg", &sum, &cache).unwrap_err().contains("only https"));
    assert!(fetch(&url, "abc", &cache).unwrap_err().contains("invalid sha256"));
}

#[test]
fn unpacks_zips_and_dmgs() {
    let t = Tmp::new("unpack");
    let staging = t.0.join("staging");
    std::fs::create_dir_all(&staging).unwrap();
    fake_app(&staging, "2.0");

    let zip = t.0.join("Fake.zip");
    assert!(Command::new("/usr/bin/ditto").args(["-c", "-k", "--keepParent"]).arg(staging.join("Fake.app")).arg(&zip).status().unwrap().success());
    let u = unpack(&zip, &t.0.join("scratch-zip")).unwrap();
    let app = find_app(&u.root, "Fake").unwrap();
    assert_eq!(inspect(&app).unwrap().unwrap().version, "2.0");
    assert!(find_app(&u.root, "Other").is_err());
    drop(u);
    assert!(!t.0.join("scratch-zip").exists());

    let dmg = t.0.join("Fake.dmg");
    assert!(
        Command::new("/usr/bin/hdiutil")
            .args(["create", "-quiet", "-fs", "HFS+", "-volname", "Fake", "-srcfolder"])
            .arg(&staging)
            .arg(&dmg)
            .status()
            .unwrap()
            .success()
    );
    let scratch = t.0.join("scratch-dmg");
    let u = unpack(&dmg, &scratch).unwrap();
    let app = find_app(&u.root, "Fake").unwrap();
    assert_eq!(inspect(&app).unwrap().unwrap().version, "2.0");
    drop(u);
    assert!(!scratch.exists(), "the image is detached and the scratch dir removed");

    let pkg = t.0.join("Fake.pkg");
    std::fs::write(&pkg, b"xar!rest").unwrap();
    assert!(unpack(&pkg, &t.0.join("scratch-pkg")).unwrap_err().contains("need root"));
}

#[test]
fn refuses_bundles_without_the_team_id() {
    let t = Tmp::new("verify");
    let app = fake_app(&t.0, "1.0");
    let err = verify(&app, "XSYZ3E4B7D").unwrap_err();
    assert!(err.contains("no Team ID"), "{err}");
    // A broken signature is caught before the Team ID.
    std::fs::write(app.join("Contents/MacOS/Fake"), b"changed").unwrap();
    assert!(verify(&app, "XSYZ3E4B7D").unwrap_err().contains("invalid code signature"));
}

#[test]
fn installs_and_trashes() {
    let t = Tmp::new("install");
    let home = t.0.join("home");
    let apps = t.0.join("Applications");
    std::fs::create_dir_all(&apps).unwrap();
    let dest = apps.join("Fake.app");

    let v1 = fake_app(&t.0.join("v1"), "1.0");
    install(&v1, &dest, &home).unwrap();
    assert_eq!(inspect(&dest).unwrap().unwrap().version, "1.0");
    assert!(v1.exists(), "install copies");

    let v2 = fake_app(&t.0.join("v2"), "2.0");
    install(&v2, &dest, &home).unwrap();
    assert_eq!(inspect(&dest).unwrap().unwrap().version, "2.0");
    assert_eq!(inspect(&home.join(".Trash/Fake.app")).unwrap().unwrap().version, "1.0", "the old version went to the Trash");

    let gone = trash(&dest, &home).unwrap();
    assert_eq!(gone, home.join(".Trash/Fake 2.app"));
    assert!(!dest.exists());
    assert!(!apps.join(".Fake.app.rig-tmp").exists());
}

#[test]
fn running_check_escapes_the_path() {
    assert!(!is_running(Path::new("/Applications/No Such (App).app")));
    assert_eq!(regex_escape("/A/B (1).app"), "/A/B \\(1\\)\\.app");
}

fn pids(app: &Path) -> Vec<String> {
    let out = Command::new("/usr/bin/pgrep").arg("-f").arg(process_pattern(app)).output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
}

/// `<dir>/Fake.app` that stays open when run: fake_app's own executable exits at once.
fn lasting_app(dir: &Path, version: &str) -> PathBuf {
    let app = fake_app(dir, version);
    let src = dir.join("fake.rs");
    std::fs::write(&src, "fn main() { std::thread::sleep(std::time::Duration::from_secs(60)) }").unwrap();
    assert!(Command::new("rustc").arg(&src).arg("-o").arg(app.join("Contents/MacOS/Fake")).status().unwrap().success());
    assert!(Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(&app).status().unwrap().success());
    app
}

#[test]
fn compares_versions() {
    for (a, b, older) in [("0.31.2", "0.31.3", true), ("1.9", "1.10", true), ("0.31.3", "0.31.3", false), ("1.0.2", "1.0.0", false), ("2", "2.0", false)] {
        assert_eq!(is_older(a, b), Some(older), "{a} < {b}");
    }
    assert_eq!(is_older("2.0b3", "2.0"), None);
    assert_eq!(is_older("1.0", ""), None);
}

#[test]
fn updating_a_running_app_reopens_it_and_a_closed_one_stays_closed() {
    let tmp = Tmp::new("reopen");
    let root = tmp.0.canonicalize().unwrap();
    let (home, dest) = (root.join("home"), root.join("Applications/Fake.app"));
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    install(&lasting_app(&root.join("v1"), "1.0"), &dest, &home).unwrap();
    let v2 = lasting_app(&root.join("v2"), "2.0");

    install_and_reopen(&v2, &dest, &home).unwrap();
    assert!(!is_running(&dest), "a closed app stays closed");

    let mut child = Command::new(dest.join("Contents/MacOS/Fake")).spawn().unwrap();
    let old = child.id().to_string();
    let reaper = std::thread::spawn(move || child.wait());
    let result = install_and_reopen(&lasting_app(&root.join("v3"), "3.0"), &dest, &home);
    let new = pids(&dest);
    let _ = Command::new("/usr/bin/pkill").arg("-f").arg(process_pattern(&dest)).status();
    result.unwrap();
    reaper.join().unwrap().unwrap();
    assert_eq!(inspect(&dest).unwrap().unwrap().version, "3.0");
    assert_eq!(new.len(), 1);
    assert_ne!(new[0], old);
}

#[test]
fn relaunch_restarts_a_running_app_and_leaves_a_closed_one_closed() {
    let tmp = Tmp::new("relaunch");
    // Processes report the real path, not the /var symlink.
    let app = lasting_app(&tmp.0.canonicalize().unwrap(), "1.0");
    let exe = app.join("Contents/MacOS/Fake");

    assert_eq!(relaunch(&app), Ok(false));
    assert!(!is_running(&app), "a closed app stays closed");

    let mut child = Command::new(&exe).spawn().unwrap();
    let old = child.id().to_string();
    assert_eq!(pids(&app), [old.clone()]);
    // Reap it as launchd would, so it does not linger as a zombie.
    let reaper = std::thread::spawn(move || child.wait());
    assert_eq!(relaunch(&app), Ok(true));
    reaper.join().unwrap().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !is_running(&app) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let new = pids(&app);
    let _ = Command::new("/usr/bin/pkill").arg("-f").arg(process_pattern(&app)).status();
    assert_eq!(new.len(), 1);
    assert_ne!(new[0], old);
}
