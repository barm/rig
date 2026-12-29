# rig design

## Goals

- Describe a Mac's setup declaratively: preferences, key remaps, input devices, the Dock, apps and their config files.
- Show a plan before changing anything; apply only the difference; undo what you stop managing.
- Keep the program separate from anyone's configs: `rig` is open source, configs are private repos that depend on it.
- Let people share modules without touching the engine.
- Reproducible: two Macs set up a month apart get the same versions unless you choose to update.

## Pieces

```
rig (this repo)                 shared Pkl modules             your config repo (private)
  Rust engine + CLI       <---    versioned packages     <---    machines/*.pkl
  built-in actions                pinned by checksum             profiles/*.pkl
  pkl/: core + macOS library                                     PklProject (+ lockfile)
```

## Two layers of modules

**Built-in actions** (Rust, a small fixed set). Each can read the current state, compare it with the desired state,
apply the difference and undo it:

| Kind | Does |
|---|---|
| `defaults` | One preference key, read and written through CFPreferences (not by editing plists, so `cfprefsd` stays in sync). Optional current-host scope; `expandHome` writes a `~/` string as an absolute path. |
| `file` | A whole file with given contents (and mode). |
| `directory` | A directory that must exist; created if missing, never deleted. |
| `symlink` | A symbolic link. |
| `app` | A Mac app from a pinned DMG/ZIP download: checksum, code signature, Team ID and Gatekeeper checked before install. |
| `dock-folder` | A folder tile in the Dock (`persistent-others`), merged into the list by path so other tiles and the Dock's own keys stay; removal takes it out or restores the earlier tile. |
| `command` | Escape hatch: `check` (exit 0 = already done), `apply`, optional `undo`. |
| later | `structured-merge` (only some keys of a JSON/TOML/plist file), `app` from PKG or GitHub release, `nix`, `brew`, `mas`, `launch-agent`, `hid-remap` (IOKit), `default-handler`, `manual` (privacy permissions macOS won't let programs grant). |

**Composites** (pure Pkl). `Trackpad`, `Dock`, `keyboard.Remap`, an app module such as `Moon`: a Pkl class whose
`children` are other resources. Most macOS settings are a few `defaults` writes plus a follow-up step, so the macOS
library and shared app modules are plain Pkl. Evaluating Pkl cannot run anything, so a shared module can only
declare resources, and every `command` appears verbatim in the plan.

## Evaluation

`rig` runs `pkl eval` on a machine file. The file amends `pkl/Machine.pkl`, whose `output` flattens composites into a
JSON list of built-in actions (the IR, see `crates/rig-model`). A composite's `effects` and `dependsOn` are passed down
to its children. `rig plan --ir file.json` skips Pkl and reads the IR directly (used by tests).

## Plan and apply

1. Evaluate → list of actions, each with a stable `id` (e.g. `defaults:com.apple.dock:autohide`).
2. Read the current state of each and compare. Preferences compare numerically (`1` equals `1.0`, `true` equals `1`).
3. Compare with the ledger: anything `rig` managed before that is no longer in the config is planned for removal.
4. Apply in order (dependencies first), record prior values in the ledger, then run follow-up effects once each.

**No Terraform-style state.** The Mac is the source of truth and is read every time. The ledger
(`~/Library/Application Support/rig/ledger.json`, or `$RIG_STATE_DIR`) only records which ids `rig` manages and what
each value was before `rig` first changed it, so removal can restore it:

- `defaults`: restore the prior value, or delete the key if there was none.
- `file` / `symlink`: delete it if `rig` created it; leave it if it existed before.
- `command`: run `undo` if given.

**Effects** (deduplicated, run after apply if any resource asking for them changed): `restart:<Process>`
(`killall`), `relaunch:<App>` (quit and reopen an app that reads its settings at launch, if it is running),
`activate-settings` (`activateSettings -u`, makes input-device prefs take effect without logout),
`logout` (printed as a notice).

**Root.** `rig` runs as your user. Root-only actions (later: `pmset`, PKG installs) will be batched into one `sudo`
call and marked in the plan.

## Software versions

Homebrew always installs the newest version, so `rig` keeps its own lockfile (`rig.lock`, committed in your config
repo). Only `rig update [name]` changes versions, showing the diff first. Backends just fetch what the lock says:

- **direct** (default for GUI apps): exact URL + sha256 + Team ID. Homebrew's public cask data may be used to *find*
  the URL; Homebrew itself never runs.
- **nix** (command-line tools): `rig` generates a small flake pinned to one nixpkgs commit; you never write Nix.
- **brew**: fallback, shown as *floating* in the plan.

Apps that update themselves: `updates = "self"` (the version is a minimum: older copies are updated, newer ones left alone) or `"pinned"` (also turns
off the app's update checks).

## Why Pkl

Typed, with value constraints checked before anything runs; `amends` gives base profile + per-machine overrides;
packages with versions, checksums and a lockfile are built in; renders JSON/YAML/plist for app config files; has
a language server. Considered: Starlark (runner-up: more programmable, weaker types, no packages), HCL, CUE, Nix,
TypeScript.

## Why Rust

Matches the author's other projects, single static binary, good CLI and test tooling; `core-foundation`/`objc2`
cover the macOS APIs. Swift would be reasonable if most work became AppKit calls.

## Compared with nix-darwin

nix-darwin + home-manager already covers much of this (preferences, Dock, Caps Lock, launchd, packages, flake-pinned
shared modules). What `rig` adds: a plan of preference changes before applying, restoring values you stop managing,
drift detection by reading live state, verified GUI app installs without Homebrew's floating versions, and no Nix
language. We intend to compare both on real machines.

## Roadmap

- **v0**: Pkl evaluation, `defaults`, `file`, `symlink`, `command`; plan/apply; ledger and restore; effects;
  macOS library for trackpad, mouse, Dock, key remap (hidutil + LaunchAgent); `rig capture` to discover keys.
- **v1**: `app` installer with signature checks (done: DMG/ZIP, pins in the config), `rig.lock` + `rig update`, `structured-merge`, nix backend,
  IOKit key remap, Dock folders (done: `dock-folder`), Dock app list, root batching.
- **v2**: external actions over a stdio protocol, `rig bootstrap`, scheduled drift checks, module index.
