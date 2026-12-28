use anyhow::{Result, anyhow, bail};
use clap::{Parser, Subcommand};
use rig_engine::Env;
use rig_model::Value;
use rig_prefs::Scope;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

/// Declarative configuration for Macs.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show what applying CONFIG would change (runs each command resource's check).
    Plan {
        /// A machine .pkl file, an IR .json file, or a config directory. Default: $RIG_CONFIG, else ~/.config/rig.
        config: Option<PathBuf>,
    },
    /// Converge this Mac to CONFIG.
    Apply {
        config: Option<PathBuf>,
        /// Do not ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
    /// Start managing everything in CONFIG that already matches, without changing it.
    Adopt { config: Option<PathBuf> },
    /// Create a starter config in DIR (default: ~/.config/rig).
    Init { dir: Option<PathBuf> },
    /// List the resources rig manages on this Mac.
    Status,
    /// Find preference keys: `capture start`, change settings in System Settings, then `capture diff`.
    Capture {
        #[command(subcommand)]
        step: CaptureStep,
    },
}

#[derive(Subcommand)]
enum CaptureStep {
    /// Snapshot every preference domain.
    Start,
    /// Print Pkl for every preference that changed since `capture start`.
    Diff {
        /// Only these domains (default: all, minus ones macOS changes constantly in the background).
        domains: Vec<String>,
    },
}

fn main() {
    if let Err(e) = run(Cli::parse()) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let env = Env::from_environment().map_err(|e| anyhow!(e))?;
    match cli.command {
        Cmd::Plan { config } => {
            let plan = rig_engine::plan(&load(config, &env)?, &env).map_err(|e| anyhow!(e))?;
            if plan.is_empty() {
                println!("No changes. {} resources match.", plan.unchanged);
            } else {
                println!("{plan}");
            }
        }
        Cmd::Apply { config, yes } => {
            let plan = rig_engine::plan(&load(config, &env)?, &env).map_err(|e| anyhow!(e))?;
            if plan.is_empty() {
                println!("No changes. {} resources match.", plan.unchanged);
                return Ok(());
            }
            println!("{plan}\n");
            if !yes && !confirm("Apply these changes?")? {
                bail!("cancelled");
            }
            let report = rig_engine::apply(plan, &env).map_err(|e| anyhow!(e))?;
            for id in &report.applied {
                println!("  ✓ {id}");
            }
            for (effect, result) in &report.effects {
                match result {
                    Ok(()) => println!("  ✓ {effect}"),
                    Err(e) => println!("  ✗ {e}"),
                }
            }
            if let Some((id, err)) = report.failed {
                match report.skipped.len() {
                    0 => bail!("{id}: {err}"),
                    n => bail!("{id}: {err}\nStopped, so {n} more not attempted: {}.", report.skipped.join(", ")),
                }
            }
        }
        Cmd::Adopt { config } => {
            let n = rig_engine::adopt(&load(config, &env)?, &env).map_err(|e| anyhow!(e))?;
            println!("Now managing {n} more resources. Removing them from the config will restore today's values.");
        }
        Cmd::Status => {
            let ledger = rig_engine::ledger::Ledger::load(&env.state_dir).map_err(|e| anyhow!(e))?;
            println!("{} ({} resources)", rig_engine::ledger_path(&env).display(), ledger.entries.len());
            for (id, e) in &ledger.entries {
                println!("  {id}  [{}]", e.action.kind());
            }
        }
        Cmd::Capture { step } => capture(step, &env)?,
        Cmd::Init { dir } => init(dir.unwrap_or_else(|| default_config_dir(&env)))?,
    }
    Ok(())
}

fn load(config: Option<PathBuf>, env: &Env) -> Result<rig_model::Config> {
    let path = resolve_config(config, env)?;
    let module_path = rig_eval::install_library(&env.state_dir).map_err(|e| anyhow!(e))?;
    rig_eval::load(&path, Some(&module_path)).map_err(|e| anyhow!(e))
}

fn default_config_dir(env: &Env) -> PathBuf {
    env.home.join(".config/rig")
}

/// The config to use: the argument, else `$RIG_CONFIG`, else `~/.config/rig`. A directory means
/// `machines/<hostname>.pkl` if it exists, else `machine.pkl`.
fn resolve_config(config: Option<PathBuf>, env: &Env) -> Result<PathBuf> {
    let given = config.or_else(|| std::env::var_os("RIG_CONFIG").map(PathBuf::from));
    let path = given.clone().unwrap_or_else(|| default_config_dir(env));
    if !path.is_dir() {
        if path.exists() {
            return Ok(path);
        }
        if given.is_some() {
            bail!("{} does not exist", path.display());
        }
        bail!("no config found at {}. Run `rig init` to create one, or pass a config file.", path.display());
    }
    let host = hostname();
    let candidates: Vec<PathBuf> =
        host.iter().map(|h| path.join("machines").join(format!("{h}.pkl"))).chain(std::iter::once(path.join("machine.pkl"))).collect();
    candidates.iter().find(|c| c.is_file()).cloned().ok_or_else(|| {
        anyhow!("no machine config in {}; looked for {}", path.display(), candidates.iter().map(|c| c.display().to_string()).collect::<Vec<_>>().join(" and "))
    })
}

/// This Mac's short host name, e.g. `mac-mini`.
fn hostname() -> Option<String> {
    let out = std::process::Command::new("/bin/hostname").arg("-s").output().ok()?;
    let name = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!name.is_empty()).then_some(name)
}

const STARTER: &str = r#"// This Mac's configuration. `rig plan` shows what would change; `rig apply` makes it so.
// Removing something later and applying again puts the old value back.
//
// Settings with no module yet: `rig capture start`, change it in System Settings, then `rig capture diff`
// prints the line to paste here.
amends "modulepath:/rig/Machine.pkl"

import "modulepath:/rig/Resource.pkl"
import "modulepath:/rig/macos/dock.pkl"
import "modulepath:/rig/macos/finder.pkl"
import "modulepath:/rig/macos/input.pkl"
import "modulepath:/rig/macos/keyboard.pkl"

resources {
  // new keyboard.Remap { keys { ["caps_lock"] = "left_control" } }
  // new keyboard.Repeat { interval = 2; initialDelay = 15 }
  // new input.Trackpad { speed = 2; tapToClick = true }
  // new input.Mouse { speed = 1.5 }
  // new dock.Dock { position = "left"; autohide = true; showRecents = false }
  // new finder.Finder { showAllExtensions = true; showPathBar = true }
  // new Resource.Defaults { domain = "com.apple.screencapture"; key = "location"; value = "~/Desktop" }
}
"#;

fn init(dir: PathBuf) -> Result<()> {
    let file = dir.join("machine.pkl");
    if file.exists() {
        bail!("{} already exists", file.display());
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::write(&file, STARTER)?;
    println!("Created {}. Uncomment what you want, then run `rig plan`.", file.display());
    println!("For different Macs, add machines/<hostname>.pkl; this one is {}.", hostname().unwrap_or_else(|| "unknown".into()));
    Ok(())
}

fn confirm(question: &str) -> Result<bool> {
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

type Snapshot = BTreeMap<String, BTreeMap<String, Value>>;

fn snapshot() -> Snapshot {
    let mut out = Snapshot::new();
    for scope in [Scope::ANY_HOST, Scope::CURRENT_HOST] {
        for domain in rig_prefs::domains(scope) {
            let name = if scope.current_host { format!("currentHost:{domain}") } else { domain.clone() };
            out.insert(name, rig_prefs::snapshot(&domain, scope));
        }
    }
    out
}

fn capture(step: CaptureStep, env: &Env) -> Result<()> {
    let path = env.state_dir.join("capture.json");
    match step {
        CaptureStep::Start => {
            let snap = snapshot();
            std::fs::create_dir_all(&env.state_dir)?;
            std::fs::write(&path, serde_json::to_string(&snap)?)?;
            println!("Snapshot of {} domains saved. Change settings now, then run `rig capture diff [DOMAIN...]`.", snap.len());
        }
        CaptureStep::Diff { domains } => {
            let before: Snapshot =
                serde_json::from_str(&std::fs::read_to_string(&path).map_err(|e| anyhow!("{}: {e} (run `rig capture start` first)", path.display()))?)?;
            let after = snapshot();
            let empty = BTreeMap::new();
            let mut any = false;
            for (name, now) in &after {
                let was = before.get(name).unwrap_or(&empty);
                let (domain, current_host) = match name.strip_prefix("currentHost:") {
                    Some(d) => (d, true),
                    None => (name.as_str(), false),
                };
                if if domains.is_empty() { is_noisy(domain) } else { !domains.iter().any(|d| d == domain) } {
                    continue;
                }
                for (key, value) in now {
                    if was.get(key).is_some_and(|w| w == value) {
                        continue;
                    }
                    any = true;
                    println!("{}", pkl_defaults(domain, key, value, current_host));
                }
                for key in was.keys().filter(|k| !now.contains_key(*k)) {
                    any = true;
                    println!("// removed: {domain} {key}");
                }
            }
            if !any {
                println!("// No preference changes since `rig capture start`.");
            }
        }
    }
    Ok(())
}

/// Domains that background processes rewrite all the time; they bury real changes.
fn is_noisy(domain: &str) -> bool {
    const NOISY: &[&str] = &[
        "com.apple.SpotlightKnowledge",
        "com.apple.appleintelligencereporting",
        "com.apple.spotlight",
        "com.apple.knowledge-agent",
        "com.apple.CloudKit",
        "com.apple.biomesyncd",
        "com.apple.routined",
        "com.apple.xpc.activity2",
        "com.apple.mediaanalysisd",
        "com.apple.photoanalysisd",
        "com.apple.duetexpertd",
        "com.apple.proactive.PersonalizationPortrait",
        "com.apple.suggestions",
        "com.apple.tipsd",
        "com.apple.ncprefs",
    ];
    NOISY.iter().any(|n| domain == *n || domain.starts_with(&format!("{n}.")))
}

fn pkl_defaults(domain: &str, key: &str, value: &Value, current_host: bool) -> String {
    let host = if current_host { "; currentHost = true" } else { "" };
    format!("new Defaults {{ domain = {}; key = {}; value = {}{host} }}", pkl_string(domain), pkl_string(key), pkl_value(value))
}

fn pkl_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn pkl_value(v: &Value) -> String {
    match v {
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) if f.fract() == 0.0 && f.is_finite() => format!("{f:.1}"),
        Value::Float(f) => f.to_string(),
        Value::String(s) => pkl_string(s),
        Value::Array(items) => format!("new Listing {{ {} }}", items.iter().map(pkl_value).collect::<Vec<_>>().join("; ")),
        Value::Dict(map) => {
            format!("new Mapping {{ {} }}", map.iter().map(|(k, v)| format!("[{}] = {}", pkl_string(k), pkl_value(v))).collect::<Vec<_>>().join("; "))
        }
        Value::Data(b) => format!("null /* {} bytes of data: not supported yet */", b.len()),
        Value::Date(t) => format!("null /* date {t}: not supported yet */"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_pkl() {
        let v = Value::Dict(BTreeMap::from([("a\"b".into(), Value::Array(vec![Value::Float(2.0), Value::Bool(true)]))]));
        assert_eq!(
            pkl_defaults("com.apple.dock", "k", &v, true),
            r#"new Defaults { domain = "com.apple.dock"; key = "k"; value = new Mapping { ["a\"b"] = new Listing { 2.0; true } }; currentHost = true }"#
        );
    }
}
