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
        /// A machine .pkl file, or an IR .json file.
        config: PathBuf,
    },
    /// Converge this Mac to CONFIG.
    Apply {
        config: PathBuf,
        /// Do not ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
    /// Start managing everything in CONFIG that already matches, without changing it.
    Adopt { config: PathBuf },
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
            let plan = rig_engine::plan(&load(&config)?, &env).map_err(|e| anyhow!(e))?;
            if plan.is_empty() {
                println!("No changes. {} resources match.", plan.unchanged);
            } else {
                println!("{plan}");
            }
        }
        Cmd::Apply { config, yes } => {
            let plan = rig_engine::plan(&load(&config)?, &env).map_err(|e| anyhow!(e))?;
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
                bail!("{id}: {err}\nStopped; later steps were not attempted.");
            }
        }
        Cmd::Adopt { config } => {
            let n = rig_engine::adopt(&load(&config)?, &env).map_err(|e| anyhow!(e))?;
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
    }
    Ok(())
}

fn load(path: &std::path::Path) -> Result<rig_model::Config> {
    rig_eval::load(path).map_err(|e| anyhow!(e))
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
