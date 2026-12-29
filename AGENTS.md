# rig agent guide

Declarative Mac configuration: Pkl configs → JSON IR → Rust engine (plan, apply, ledger). Design: `docs/design.md`.

- `src/main.rs` CLI glue (`rig plan`, `rig apply`, `rig capture`); keep logic in crates
- `crates/` one job each, with their own tests (new self-contained functionality gets its own crate):
  `rig-model` (IR types, preference `Value`, parsing), `rig-eval` (runs `pkl eval`, `RIG_PKL` overrides the binary; embeds `pkl/` as `LIBRARY`, unpacked to
  `<state>/pkl` and passed as `--module-path`, so new pkl/ files must be added to `LIBRARY`),
  `rig-prefs` (CFPreferences read/write/list; all `unsafe` FFI there), `rig-apps` (app installs: download + sha256, DMG/ZIP unpack, codesign/Team ID/Gatekeeper checks, Trash),
  `rig-dock` (Dock folder tiles as plain `Value`s: match by path, add, overlay rig's keys), `rig-auth` (checks the account password with PAM; its FFI stays there), `rig-engine` (providers, plan, apply, ledger, effects)
- `pkl/` the Pkl library users import: `Resource.pkl` (base classes and built-in actions), `Machine.pkl` (flattens
  composites into the IR), `macos/*.pkl` composites for macOS settings, `apps/*.pkl` composites for apps (the app plus its settings), `shell.pkl` for zsh. A module belongs here if anyone could use
  it: what a person would choose is an option with a neutral default. Composites must lower to built-in actions; no new Rust for
  a setting that is just preference writes
- `examples/` sample machine config (`studio.pkl`), the ids it must flatten to (`studio.ids`, checked by a rig-eval test
  when `pkl` or `$RIG_TEST_PKL` exists, skipped otherwise) and a hand-written IR (`studio.json`, usable with `rig plan`)

Tests must not change real user settings: preference tests use a throwaway domain (`dev.rig.test.*`) and delete it;
engine tests use temp dirs and `RIG_STATE_DIR`; `dock-folder` tests point its hidden `domain` at a throwaway domain,
and test configs that get applied must not carry `restart:` or `relaunch:` effects (they would restart the real process). `cargo fmt` touched files before committing. Land changes via PRs off main.
