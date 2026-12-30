# rig

Declarative configuration for Macs. You describe how a Mac should be set up — key remaps, trackpad and mouse
speed, the Dock, apps and their config files — in [Pkl](https://pkl-lang.org), and `rig` shows a plan of what
would change and then applies it, Terraform-style.

```sh
rig init                          # create ~/.config/rig/machine.pkl
rig plan                          # what would change, and the follow-up steps (restart Dock, ...)
rig apply                         # converge this Mac to the config
rig adopt                         # manage what already matches, without changing it
rig status                        # what rig manages here
rig capture start                 # snapshot preferences, change something in System Settings, then:
rig capture diff                  # print the Pkl for what changed
```

The config is the argument if given, else `$RIG_CONFIG`, else `~/.config/rig`. In a directory, rig uses
`machines/<hostname>.pkl` if there is one, else `machine.pkl`, so one repo can hold every Mac (a machine file can
`amends "../machine.pkl"` to share a base). rig carries its Pkl library and configs import it as
`modulepath:/rig/...`. See [examples/studio.pkl](examples/studio.pkl) for a fuller config. Removing a resource from your config undoes it on the
next apply: preferences go back to their earlier value, files rig created are deleted and files it replaced are
restored from backup.

`rig` is the program plus a standard library of Pkl modules. Your own configs live in a separate (private) repo
that depends on it, so the tool can be shared without sharing your setup. See [docs/design.md](docs/design.md).

Status: early. Supports preferences (`defaults`), files, directories, symlinks, guarded commands, apps and folders in the Dock,
with plan, apply and restore-on-removal. An app is installed from a pinned download (DMG or ZIP) only after its checksum, code
signature, Team ID and Gatekeeper check pass. An installed app older than the config's version is updated the same way, and
a newer one is left alone (`updates = "pinned"` keeps exactly that version). Removing it from the config moves it to the Trash if rig installed it.
A Dock folder (`new Resource.DockFolder { path = "~/Desktop/Screenshots" }`, or `folders` on `dock.Dock`) is added
next to Downloads without touching the Dock's other folders. `screenshots.Screenshots { location = "~/Desktop/Screenshots" }`
creates the folder before pointing screenshots at it.

## Install

Apple silicon builds are on the [Releases](https://github.com/barm/rig/releases) page:

```sh
curl -fsSLO https://github.com/barm/rig/releases/latest/download/rig-aarch64-apple-darwin.tar.gz
curl -fsSL https://github.com/barm/rig/releases/latest/download/rig-aarch64-apple-darwin.tar.gz.sha256 | shasum -a 256 -c
mkdir -p ~/.local/bin && tar -xzf rig-aarch64-apple-darwin.tar.gz -C ~/.local/bin rig
gh attestation verify rig-aarch64-apple-darwin.tar.gz --repo barm/rig   # optional: built by this repo's workflow
```

Download with `curl`, not a browser: the binary is not notarized yet, so Gatekeeper blocks a browser download.
Or build from source with `cargo install --locked --path .`.

## Modules

Imported as `modulepath:/rig/...`; the options are documented in each file.

| Module | What it does |
|---|---|
| `macos/dock`, `finder`, `input`, `keyboard`, `screenshots` | macOS's own settings |
| `macos/loginItem` | open an app at every login |
| `macos/wallpaper` | the desktop picture |
| `macos/lockAtLogin` | log in automatically, then lock the screen |
| `macos/menuBarHostname` | the Mac's name in the menu bar, through SwiftBar |
| `shell` | `~/.zshrc` with plugins, aliases and a starship prompt |
| `apps/rectangle` | the Rectangle window manager and its shortcuts |
| `apps/vicinae` | the Vicinae launcher, optionally in place of Spotlight |
| `apps/unnaturalScrollWheels` | traditional scrolling for mouse wheels, natural for the trackpad |
| `apps/antigravity` | the Antigravity CLI, `agy` |

- **`shell`** replaces `~/.zshrc`; rig backs up the old one, and puts it back if you remove the module.
- **`macos/menuBarHostname`:** open SwiftBar once after the first apply, or log out and in.
- **`apps/unnaturalScrollWheels`** and pasting from **`apps/vicinae`** need the Accessibility permission (System
  Settings → Privacy & Security → Accessibility), which macOS doesn't let a program grant.

## Requirements

- macOS, Rust (to build)
- The `pkl` CLI on `PATH` (or `RIG_PKL=/path/to/pkl`): <https://pkl-lang.org/main/current/pkl-cli/index.html>

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in rig by you, as defined
in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
