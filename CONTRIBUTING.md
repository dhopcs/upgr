# Contributing to upgr

Open issues and pull requests on [GitHub](https://github.com/dhopcs/upgr).
The main repository is on [Forgejo](https://git.dhopcs.org/riley/upgr) and
GitHub mirrors it both ways, so a merged PR lands in both.

If it's more than a bug fix, open an issue first. A short "I want to do X like
this" saves you writing code that won't get merged.

## Setup

You need Rust 1.95 or newer and [just](https://github.com/casey/just). You
don't need any package manager installed: the tests fake them all.

```sh
git clone https://github.com/dhopcs/upgr
cd upgr
just            # lists every recipe
```

## Day to day

| Command               | What it does                                           |
| --------------------- | ------------------------------------------------------ |
| `just demo <args>`    | run upgr against fake package managers (safe)          |
| `just run <args>`     | run upgr against your real system                      |
| `just run-cli <args>` | same, built without the GUI and background features    |
| `just test [filter]`  | run the tests                                          |
| `just fmt`            | format                                                 |
| `just lint`           | clippy on both feature sets                            |
| `just ci`             | everything CI checks; run it before you push           |

`just run` with no arguments opens the app.

### Don't test on your real system by accident

`just run install foo` really installs foo, from whatever source has it,
Docker Hub and npm included. When you want to see what a command would do,
use `just demo` or pass `-n`:

```sh
just demo updates       # fake pacman, paru, Flatpak, Cargo, npm and rustup
just demo up            # "upgrades" them, with streamed output
just run -n up          # your real system, prints commands without running them
```

`just demo` gives upgr a `PATH` with only the fakes in `demo/bin`, and a
scratch `HOME`, so your config and state stay untouched. The fakes remember
what you did until the next `just demo`. `DEMO_SPEED=0` skips their pauses,
and `DEMO_SCENARIO=locked` or `offline` makes some of them fail. More in
[demo/README.md](demo/README.md).

## Before you open a PR

Run `just ci`. It's the same checks CI runs, and all of them must pass:

- `cargo fmt --check`
- clippy with warnings as errors, with all features, with none, and for
  Windows
- the tests, with all features and with none
- rustdoc with warnings as errors
- `cargo deny check` (install with `cargo install cargo-deny`)
- `cargo check` on Rust 1.95

The no-features runs matter: the CLI-only build must compile without the
`gui` and `background` features. The first `just ci` also installs the
1.95 toolchain and the Windows target through rustup.

The lints also forbid `unsafe`, `unwrap()` outside tests, `todo!()` and
`dbg!()`, and want doc comments on public items.

## Tests

- Unit tests live next to the code.
- [tests/cli.rs](tests/cli.rs) runs the real binary with an isolated `PATH`.
- GUI tests drive the app headlessly with
  [egui_kittest](https://crates.io/crates/egui_kittest), so they need no
  display.

Sources don't run anything themselves. A source turns an `Operation` into
`CommandSpec`s, and parses the tool's output into `Package`s. So to test one,
assert on the commands it builds, and feed its parser output you captured
from the real tool. Never call the real tool from a test.

## Where things are

```
src/
├── manager/        the Manager trait, the registry, shared output parsers
│   ├── builtin/    one file per package manager
│   ├── custom.rs   sources defined in the config file
│   └── git.rs      programs built from git repositories
├── exec/           running commands: sudo, capture, streaming, cancel
├── engine.rs       config + sources + runner, used by both frontends
├── diagnose.rs     turns failures into plain explanations
├── config/         the TOML config and theme palette
├── automation/     rules, evaluating them, run history, notification text
├── service/        the background process: tray, scheduler, notifications, IPC
├── cli/            arguments and terminal output
└── gui/            the egui app, one file per page in views/
```

The CLI and the GUI are thin layers over `engine.rs`. If a change is needed
in both, it probably belongs in the engine.

## Adding a package manager

1. Add `src/manager/builtin/<name>.rs` with a struct that implements
   `Manager`:
   - `meta`: id, name, description and family
   - `is_available`: is the tool on `PATH`
   - `commands`: the commands for an operation, or `None` if the tool can't
     do it
   - `parse`: turn the output of `search`, `installed` and `updates` into
     packages
2. Register it in `detect()` in
   [src/manager/builtin/mod.rs](src/manager/builtin/mod.rs).
3. Test the commands it builds, and its parser against real output.
4. Add it to the supported sources table in the README.

The CLI, the GUI, settings and `upgr up` pick it up from the registry, so
that's all.

## Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org): `feat:`,
`fix:`, `docs:` and so on. The changelog and the next version are generated
from them, so write the subject line for someone reading release notes.

## Demo recordings

The clips in the README come from `just record-terminal` and
`just record-gui`. You only need them if you change something they show. See
[demo/README.md](demo/README.md) for what they need installed.

## Releases

Maintainers only. [release-plz](https://release-plz.dev) keeps a release PR
open on Forgejo with the next version and changelog. Merging it tags the
release, and [dist](https://axodotdev.github.io/cargo-dist) builds it for
x86_64 and aarch64, publishes it on Forgejo and copies it to GitHub.

If a release fails halfway, run the Release workflow by hand with the same
tag. It skips assets that are already uploaded.

## License

upgr is dual licensed under [MIT](LICENSE-MIT) and
[Apache-2.0](LICENSE-APACHE). Unless you say otherwise, anything you
contribute is licensed the same way, with no extra terms.
