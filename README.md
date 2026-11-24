# rig

Declarative configuration for Macs. You describe how a Mac should be set up — key remaps, trackpad and mouse
speed, the Dock, apps and their config files — in [Pkl](https://pkl-lang.org), and `rig` shows a plan of what
would change and then applies it, Terraform-style.

```sh
rig plan  machines/studio.pkl     # what would change, what needs root, follow-up steps
rig apply machines/studio.pkl     # converge this Mac to the config
```

`rig` is the program plus a standard library of Pkl modules. Your own configs live in a separate (private) repo
that depends on it, so the tool can be shared without sharing your setup. See [docs/design.md](docs/design.md).

Status: early. v0 supports preferences (`defaults`), files, symlinks and guarded commands, with plan, apply and
restore-on-removal.

## Requirements

- macOS, Rust (to build)
- The `pkl` CLI on `PATH` (or `RIG_PKL=/path/to/pkl`): <https://pkl-lang.org/main/current/pkl-cli/index.html>
