//! End-to-end plan/apply/remove against a temp home, a temp state dir and a throwaway preference domain.

use super::*;
use rig_model::Value;
use rig_prefs::Scope;

struct Sandbox {
    env: Env,
    domain: String,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root = std::env::temp_dir().join(format!("rig-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        Sandbox {
            env: Env { state_dir: root.join("state"), home: root.join("home"), password: Default::default() },
            domain: format!("dev.rig.test.engine-{name}-{}", std::process::id()),
        }
    }

    fn config(&self, json: &str) -> Config {
        Config::from_json(&json.replace("DOMAIN", &self.domain)).unwrap()
    }

    fn converge(&self, config: &Config) -> Report {
        let report = apply(plan(config, &self.env).unwrap(), &self.env).unwrap();
        assert!(report.failed.is_none(), "{:?}", report.failed);
        let again = plan(config, &self.env).unwrap();
        assert!(again.is_empty(), "not idempotent:\n{again}");
        report
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        for k in rig_prefs::keys(&self.domain, Scope::ANY_HOST) {
            let _ = rig_prefs::write(&self.domain, &k, None, Scope::ANY_HOST);
        }
        let _ = std::fs::remove_dir_all(self.env.home.parent().unwrap());
        let _ = std::fs::remove_file(std::env::var("HOME").unwrap() + &format!("/Library/Preferences/{}.plist", self.domain));
    }
}

#[test]
fn defaults_apply_then_restore_on_removal() {
    let sb = Sandbox::new("defaults");
    rig_prefs::write(&sb.domain, "speed", Some(&Value::Float(1.0)), Scope::ANY_HOST).unwrap();

    let config = sb.config(
        r#"{"resources":[
          {"kind":"defaults","id":"speed","domain":"DOMAIN","key":"speed","value":2.5},
          {"kind":"defaults","id":"flag","domain":"DOMAIN","key":"flag","value":true}
        ]}"#,
    );
    let p = plan(&config, &sb.env).unwrap();
    let text = p.to_string();
    assert!(text.contains("~ speed  1.0 → 2.5"), "{text}");
    assert!(text.contains("+ flag  (unset) → true"), "{text}");
    sb.converge(&config);
    assert_eq!(rig_prefs::read(&sb.domain, "speed", Scope::ANY_HOST), Some(Value::Float(2.5)));

    // A second change keeps the original prior value.
    let config2 = sb.config(r#"{"resources":[{"kind":"defaults","id":"speed","domain":"DOMAIN","key":"speed","value":3.0}]}"#);
    sb.converge(&config2);
    assert_eq!(rig_prefs::read(&sb.domain, "flag", Scope::ANY_HOST), None, "flag was unset before rig, so removal deletes it");

    // Removing everything restores the original.
    sb.converge(&Config::default());
    assert_eq!(rig_prefs::read(&sb.domain, "speed", Scope::ANY_HOST), Some(Value::Float(1.0)));
    assert!(Ledger::load(&sb.env.state_dir).unwrap().entries.is_empty());
}

#[test]
fn files_are_backed_up_and_restored() {
    let sb = Sandbox::new("files");
    let existing = sb.env.home.join("existing.conf");
    std::fs::write(&existing, "mine").unwrap();

    let config = sb.config(
        r#"{"resources":[
          {"kind":"file","id":"new","path":"~/dir/new.conf","content":"hello\n","mode":"600"},
          {"kind":"file","id":"existing","path":"~/existing.conf","content":"rig's"},
          {"kind":"symlink","id":"link","path":"~/link","target":"~/dir/new.conf","dependsOn":["new"]}
        ]}"#,
    );
    sb.converge(&config);
    assert_eq!(std::fs::read_to_string(sb.env.home.join("dir/new.conf")).unwrap(), "hello\n");
    assert_eq!(std::fs::metadata(sb.env.home.join("dir/new.conf")).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "rig's");
    assert_eq!(std::fs::read_to_string(sb.env.home.join("link")).unwrap(), "hello\n");

    sb.converge(&Config::default());
    assert!(!sb.env.home.join("dir/new.conf").exists());
    assert!(std::fs::symlink_metadata(sb.env.home.join("link")).is_err());
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "mine");
}

#[test]
fn commands_use_check_apply_and_undo() {
    let sb = Sandbox::new("commands");
    let marker = sb.env.home.join("marker");
    let config = sb.config(
        r#"{"resources":[{"kind":"command","id":"touch","check":"test -f ~/marker","apply":"touch ~/marker","undo":"rm ~/marker","effects":["logout"]}]}"#,
    );
    let p = plan(&config, &sb.env).unwrap();
    assert_eq!(p.effects(), BTreeSet::from([Effect::Logout]));
    let report = sb.converge(&config);
    assert_eq!(report.applied, ["touch"]);
    assert!(marker.exists());
    sb.converge(&Config::default());
    assert!(!marker.exists());
}

#[test]
fn a_failing_command_stops_the_apply() {
    let sb = Sandbox::new("failing");
    let config = sb.config(
        r#"{"resources":[
          {"kind":"command","id":"bad","check":"false","apply":"true"},
          {"kind":"command","id":"after","check":"false","apply":"true"}
        ]}"#,
    );
    let report = apply(plan(&config, &sb.env).unwrap(), &sb.env).unwrap();
    let (id, err) = report.failed.unwrap();
    assert_eq!(id, "bad");
    assert!(err.contains("check still fails"), "{err}");
    assert!(report.applied.is_empty());
}

#[test]
fn dependencies_order_steps_and_cycles_fail() {
    let sb = Sandbox::new("order");
    let config = sb.config(
        r#"{"resources":[
          {"kind":"command","id":"b","check":"false","apply":"true","dependsOn":["a"]},
          {"kind":"command","id":"a","check":"false","apply":"true"}
        ]}"#,
    );
    let ids: Vec<_> = plan(&config, &sb.env).unwrap().steps.into_iter().map(|s| s.id).collect();
    assert_eq!(ids, ["a", "b"]);

    let cyclic = sb.config(
        r#"{"resources":[
          {"kind":"command","id":"a","check":"true","apply":"true","dependsOn":["b"]},
          {"kind":"command","id":"b","check":"true","apply":"true","dependsOn":["a"]}
        ]}"#,
    );
    assert!(plan(&cyclic, &sb.env).unwrap_err().contains("cycle"));
}

#[test]
fn refuses_to_replace_a_real_file_with_a_link() {
    let sb = Sandbox::new("refuse");
    std::fs::write(sb.env.home.join("real"), "x").unwrap();
    let config = sb.config(r#"{"resources":[{"kind":"symlink","id":"l","path":"~/real","target":"/tmp"}]}"#);
    assert!(plan(&config, &sb.env).unwrap_err().contains("not a symlink"));
}

use std::os::unix::fs::PermissionsExt;

#[test]
fn password_commands_get_the_password_on_stdin() {
    let mut sb = Sandbox::new("password");
    sb.env.password = crate::password::Password::preset("s3cret pass");
    let config = sb.config(
        r#"{"resources":[
          {"kind":"command","id":"one","check":"test -f ~/one","apply":"read -r p; printf %s \"$p\" > ~/one","password":true},
          {"kind":"command","id":"two","check":"test -f ~/two","apply":"read -r p; printf %s \"$p\" > ~/two","password":true},
          {"kind":"command","id":"plain","check":"test -f ~/plain","apply":"if read -r p; then printf %s \"$p\"; fi > ~/plain"}
        ]}"#,
    );
    let shown = plan(&config, &sb.env).unwrap().to_string();
    assert_eq!(shown.matches("asks for your password").count(), 2, "{shown}");
    sb.converge(&config);
    assert_eq!(std::fs::read_to_string(sb.env.home.join("one")).unwrap(), "s3cret pass");
    assert_eq!(std::fs::read_to_string(sb.env.home.join("two")).unwrap(), "s3cret pass");
    // A command without `password` never sees it.
    assert_eq!(std::fs::read_to_string(sb.env.home.join("plain")).unwrap(), "");
    assert!(!format!("{:?}", sb.env).contains("s3cret"));
}

#[test]
fn password_commands_fail_cleanly_without_a_terminal() {
    // Under `cargo test` with no preset password and stdin/tty detached, asking must error, not hang.
    if std::fs::OpenOptions::new().read(true).open("/dev/tty").is_ok() {
        return; // run from a terminal: asking would prompt the developer
    }
    let sb = Sandbox::new("password-notty");
    let config = sb.config(r#"{"resources":[{"kind":"command","id":"p","check":"false","apply":"true","password":true}]}"#);
    let report = apply(plan(&config, &sb.env).unwrap(), &sb.env).unwrap();
    let (_, err) = report.failed.unwrap();
    assert!(err.contains("no terminal"), "{err}");
}
