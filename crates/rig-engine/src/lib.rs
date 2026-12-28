//! Plan and apply: compare a config with the live machine and the ledger, then converge.

pub mod ledger;
pub mod password;
mod providers;

use ledger::{Entry, Ledger};
use providers::Observed;
use rig_model::{Action, Config, Effect, Resource};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

/// Where rig keeps its ledger and backups, and the home directory `~/` expands to.
#[derive(Debug, Clone)]
pub struct Env {
    pub state_dir: PathBuf,
    pub home: PathBuf,
    /// Asked for on first use by a Command with `password = true`; see [password].
    pub password: password::Password,
}

impl Env {
    /// `$RIG_STATE_DIR`, else `~/Library/Application Support/rig`.
    pub fn from_environment() -> Result<Env, String> {
        let home = PathBuf::from(std::env::var("HOME").map_err(|_| "HOME is not set")?);
        let state_dir = std::env::var("RIG_STATE_DIR").map(PathBuf::from).unwrap_or_else(|_| home.join("Library/Application Support/rig"));
        Ok(Env { state_dir, home, password: Default::default() })
    }

    pub fn expand(&self, path: &str) -> PathBuf {
        match path.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None if path == "~" => self.home.clone(),
            None => PathBuf::from(path),
        }
    }
}

#[derive(Debug)]
pub enum Op {
    Apply { resource: Resource, observed: Observed },
    Remove { entry: Entry },
}

#[derive(Debug)]
pub struct Step {
    pub id: String,
    pub op: Op,
    /// Human-readable change, e.g. `1.0 → 2.5`.
    pub change: String,
}

impl Step {
    fn symbol(&self) -> char {
        match &self.op {
            Op::Remove { .. } => '-',
            Op::Apply { observed: Observed::Pref(None) | Observed::Check(_), .. } => '+',
            Op::Apply { observed: Observed::File(providers::FileState::Missing), .. } => '+',
            Op::Apply { observed: Observed::Link(providers::LinkState::Missing), .. } => '+',
            Op::Apply { observed: Observed::App(None), .. } => '+',
            Op::Apply { observed: Observed::DockTile(None), .. } => '+',
            Op::Apply { observed: Observed::Dir(providers::DirState::Missing), .. } => '+',
            Op::Apply { .. } => '~',
        }
    }

    fn effects(&self) -> &[String] {
        match &self.op {
            Op::Apply { resource, .. } => &resource.effects,
            Op::Remove { entry } => &entry.effects,
        }
    }
}

#[derive(Debug, Default)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub unchanged: usize,
    /// Resources in the config, for refreshing the ledger even when nothing changed.
    config: Vec<Resource>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Effects to run after applying, deduplicated.
    pub fn effects(&self) -> BTreeSet<Effect> {
        self.steps.iter().flat_map(|s| s.effects()).filter_map(|e| Effect::parse(e).ok()).collect()
    }
}

impl fmt::Display for Plan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for s in &self.steps {
            writeln!(f, "  {} {}  {}", s.symbol(), s.id, s.change)?;
        }
        let effects = self.effects();
        if !effects.is_empty() {
            writeln!(f, "\nThen: {}", effects.iter().map(|e| e.to_string()).collect::<Vec<_>>().join(", "))?;
        }
        let count = |c: char| self.steps.iter().filter(|s| s.symbol() == c).count();
        write!(f, "\n{} to add, {} to change, {} to remove, {} unchanged.", count('+'), count('~'), count('-'), self.unchanged)
    }
}

/// Merges duplicate ids (a resource shared by two composites) and orders by `dependsOn`, keeping config order
/// otherwise.
fn normalize(config: &Config) -> Result<Vec<Resource>, String> {
    let mut merged: Vec<Resource> = Vec::new();
    let mut index = BTreeMap::new();
    for r in &config.resources {
        match index.get(&r.id) {
            Some(&i) => {
                let m: &mut Resource = &mut merged[i];
                for e in &r.effects {
                    if !m.effects.contains(e) {
                        m.effects.push(e.clone());
                    }
                }
                for d in &r.depends_on {
                    if !m.depends_on.contains(d) {
                        m.depends_on.push(d.clone());
                    }
                }
            }
            None => {
                index.insert(r.id.clone(), merged.len());
                merged.push(r.clone());
            }
        }
    }
    // Depth-first topological order.
    let mut out = Vec::with_capacity(merged.len());
    let mut state = vec![0u8; merged.len()]; // 0 new, 1 visiting, 2 done
    fn visit(i: usize, merged: &[Resource], index: &BTreeMap<String, usize>, state: &mut [u8], out: &mut Vec<Resource>) -> Result<(), String> {
        match state[i] {
            2 => return Ok(()),
            1 => return Err(format!("dependency cycle through {}", merged[i].id)),
            _ => {}
        }
        state[i] = 1;
        for d in &merged[i].depends_on {
            visit(index[d], merged, index, state, out)?;
        }
        state[i] = 2;
        out.push(merged[i].clone());
        Ok(())
    }
    for i in 0..merged.len() {
        visit(i, &merged, &index, &mut state, &mut out)?;
    }
    Ok(out)
}

/// Reads the machine and the ledger and works out what `apply` would do. Runs each command's `check`.
pub fn plan(config: &Config, env: &Env) -> Result<Plan, String> {
    config.validate()?;
    let resources = normalize(config)?;
    let ledger = Ledger::load(&env.state_dir)?;
    let mut plan = Plan::default();

    // Removals first, so a resource that moved to a new id never has both versions at once.
    let wanted: BTreeSet<&str> = resources.iter().map(|r| r.id.as_str()).collect();
    for (id, entry) in &ledger.entries {
        if !wanted.contains(id.as_str()) {
            plan.steps.push(Step {
                id: id.clone(),
                change: providers::describe_removal(&entry.action, &entry.prior, env),
                op: Op::Remove { entry: entry.clone() },
            });
        }
    }
    for r in &resources {
        let observed = providers::observe(&r.action, env).map_err(|e| format!("{}: {e}", r.id))?;
        match providers::diff(&r.action, &observed, env).map_err(|e| format!("{}: {e}", r.id))? {
            Some(change) => plan.steps.push(Step { id: r.id.clone(), change, op: Op::Apply { resource: r.clone(), observed } }),
            None => plan.unchanged += 1,
        }
    }
    plan.config = resources;
    Ok(plan)
}

/// What happened during an apply.
#[derive(Debug, Default)]
pub struct Report {
    pub applied: Vec<String>,
    pub effects: Vec<(Effect, Result<(), String>)>,
    /// The step that failed, if any.
    pub failed: Option<(String, String)>,
    /// The steps after the one that failed, which were not attempted.
    pub skipped: Vec<String>,
}

/// Carries out a plan. Saves the ledger after every step; on a failure stops, but still runs the effects of the
/// steps that succeeded.
pub fn apply(plan: Plan, env: &Env) -> Result<Report, String> {
    let mut ledger = Ledger::load(&env.state_dir)?;
    let mut report = Report::default();
    let mut effects = BTreeSet::new();

    let mut steps = plan.steps.into_iter();
    for step in steps.by_ref() {
        let result = match &step.op {
            Op::Apply { resource, observed } => providers::apply(&step.id, &resource.action, observed, env).map(|prior| {
                // Keep the state from before rig first touched it.
                let prior = ledger.entries.get(&step.id).map(|e| e.prior.clone()).unwrap_or(prior);
                ledger.entries.insert(step.id.clone(), Entry { action: resource.action.clone(), effects: resource.effects.clone(), prior });
            }),
            Op::Remove { entry } => providers::remove(&entry.action, &entry.prior, env).map(|()| {
                ledger.entries.remove(&step.id);
            }),
        };
        match result {
            Ok(()) => {
                ledger.save(&env.state_dir)?;
                effects.extend(step.effects().iter().filter_map(|e| Effect::parse(e).ok()));
                report.applied.push(step.id);
            }
            Err(e) => {
                report.failed = Some((step.id, e));
                break;
            }
        }
    }

    report.skipped = steps.map(|step| step.id).collect();

    // Unchanged resources that rig already manages: refresh their stored definition (e.g. new effects).
    if report.failed.is_none() {
        for r in &plan.config {
            if let Some(e) = ledger.entries.get_mut(&r.id) {
                e.action = r.action.clone();
                e.effects = r.effects.clone();
            }
        }
        ledger.save(&env.state_dir)?;
    }

    for effect in effects {
        let result = run_effect(&effect, env);
        report.effects.push((effect, result));
    }
    Ok(report)
}

/// Marks resources that already match the config as managed without changing them, so removing them later
/// restores the current value. Used by `rig adopt`.
pub fn adopt(config: &Config, env: &Env) -> Result<usize, String> {
    let resources = normalize(config)?;
    let mut ledger = Ledger::load(&env.state_dir)?;
    let mut n = 0;
    for r in resources {
        if ledger.entries.contains_key(&r.id) {
            continue;
        }
        let prior = match (&r.action, providers::observe(&r.action, env)?) {
            (Action::Defaults { .. }, Observed::Pref(v)) => ledger::Prior::Value { value: v },
            (Action::File { .. }, _) => ledger::Prior::File { backup: None },
            (Action::Symlink { .. }, _) => ledger::Prior::Link { target: None },
            (Action::App { .. }, Observed::App(installed)) => ledger::Prior::App { preexisting: installed.is_some() },
            (Action::DockFolder { .. }, Observed::DockTile(tile)) => ledger::Prior::DockTile { tile },
            _ => ledger::Prior::Nothing,
        };
        ledger.entries.insert(r.id.clone(), Entry { action: r.action, effects: r.effects, prior });
        n += 1;
    }
    ledger.save(&env.state_dir)?;
    Ok(n)
}

fn run_effect(effect: &Effect, env: &Env) -> Result<(), String> {
    if std::env::var_os("RIG_SKIP_EFFECTS").is_some() {
        return Ok(());
    }
    let status = match effect {
        // killall exits 1 when the process is not running, which is fine.
        Effect::Restart(p) => std::process::Command::new("/usr/bin/killall").arg(p).stderr(std::process::Stdio::null()).status().map(|_| true),
        Effect::Relaunch(name) => return rig_apps::relaunch(&Path::new("/Applications").join(format!("{name}.app"))).map(|_| ()),
        Effect::ActivateSettings => std::process::Command::new("/System/Library/PrivateFrameworks/SystemAdministration.framework/Resources/activateSettings")
            .arg("-u")
            .env("HOME", &env.home)
            .status()
            .map(|s| s.success()),
        Effect::Logout => return Ok(()),
    };
    match status {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!("{effect} failed")),
        Err(e) => Err(format!("{effect}: {e}")),
    }
}

/// Lists the state directory's ledger path, for `rig status`.
pub fn ledger_path(env: &Env) -> PathBuf {
    Ledger::path(Path::new(&env.state_dir))
}

#[cfg(test)]
mod tests;
