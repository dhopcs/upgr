<img src="assets/icons/upgr.svg" alt="" width="96">

# upgr

**One frontend for every package manager.**

[![CI](https://git.dhopcs.org/riley/upgr/actions/workflows/ci.yml/badge.svg?branch=main)](https://git.dhopcs.org/riley/upgr/actions?workflow=ci.yml)
[![Release](https://img.shields.io/gitea/v/release/riley/upgr?gitea_url=https%3A%2F%2Fgit.dhopcs.org)](https://git.dhopcs.org/riley/upgr/releases/latest)
[![Platforms: Linux, macOS, Windows](https://img.shields.io/badge/platforms-Linux%20%7C%20macOS%20%7C%20Windows-informational)](#install)
[![Rust 1.95+](https://img.shields.io/badge/rust-1.95%2B-orange)](#from-source)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

upgr finds the package managers you already have (pacman, APT, Flatpak,
winget, Homebrew, Docker, Cargo, npm and more) and puts them behind one
command line and one app, on Linux, macOS and Windows. Check for updates
everywhere, upgrade it all at once, and search, install or remove without
remembering which tool a package came from.

![upgr app, upgrade flow](assets/readme/app-upgrade.gif)

[Install](#install) ·
[Quick start](#quick-start) ·
[Sources](#supported-sources) ·
[Commands](#commands) ·
[Configuration](#configuration) ·
[Automations](#automations)

## Install

upgr runs on Linux (x86_64 and aarch64, glibc 2.35 or newer: Debian 12,
Ubuntu 22.04, Fedora 36 and later), macOS 11 or newer (Apple silicon and
Intel) and Windows 10 or 11 (x64 and arm64). Every release is on the
[releases page](https://git.dhopcs.org/riley/upgr/releases) and its
[GitHub mirror](https://github.com/dhopcs/upgr/releases).

### Linux

On Arch and its relatives, install it from the AUR: `upgr-bin` is the
release build, `upgr` builds the same version from source.

```sh
paru -S upgr-bin
```

On Debian, Ubuntu, Fedora, openSUSE and their relatives, download the
`.deb` or `.rpm` for your machine from the release and install it:

```sh
sudo apt install ./upgr_*_amd64.deb      # or arm64
sudo dnf install ./upgr-*.x86_64.rpm     # or aarch64; zypper install works too
```

The packages add the app to your desktop's menu and completions for bash, zsh
and fish. There's no apt or dnf repository yet, so new versions come from
the releases page.

Anywhere else, download the archive for your machine, then:

```sh
tar -xf upgr-*.tar.xz
cd upgr-*/
install -Dm755 upgr ~/.local/bin/upgr
install -Dm644 upgr.desktop ~/.local/share/applications/upgr.desktop
```

Make sure `~/.local/bin` is on your `PATH`. On Linux and macOS the install
script does the same for the command:

```sh
curl -LsSf https://github.com/dhopcs/upgr/releases/latest/download/upgr-installer.sh | sh
```

Homebrew on Linux installs the command too, with `brew install dhopcs/upgr/upgr`.

### macOS (dmg or Homebrew)

Download `upgr-universal-apple-darwin.dmg` and drag upgr to Applications.
For the command line, Homebrew installs the app or just the `upgr` command:

```sh
brew install --cask dhopcs/upgr/upgr   # the app
brew install dhopcs/upgr/upgr          # the command only
```

### From source

You need Rust 1.95 or newer.

```sh
git clone https://git.dhopcs.org/riley/upgr
cd upgr
cargo install --locked --path .
install -Dm644 assets/upgr.desktop ~/.local/share/applications/upgr.desktop
```

### Windows (msi or Scoop)

Download and run `upgr-x86_64-pc-windows-msvc.msi` (or the `aarch64` one
for an ARM PC). It adds upgr to the Start menu and `upgr` to your `PATH`.
Or install it with Scoop, or with PowerShell:

```powershell
scoop install https://github.com/dhopcs/upgr/releases/latest/download/upgr.json
powershell -ExecutionPolicy Bypass -c "irm https://github.com/dhopcs/upgr/releases/latest/download/upgr-installer.ps1 | iex"
```

For sources that need administrator rights (winget's machine-wide installs,
Chocolatey), install [gsudo](https://gerardog.github.io/gsudo/)
(`winget install gerardog.gsudo`) so upgr can ask with a UAC prompt.



For a server or a container, build without the app and the background
service:

```sh
cargo install --locked --path . --no-default-features
```

| Feature | Default | Adds |
| --- | --- | --- |
| `gui` | yes | The graphical app |
| `background` | yes | `upgr daemon`: tray icon, notifications and automations |

### Shell completions

```sh
upgr completions bash > ~/.local/share/bash-completion/completions/upgr
upgr completions zsh  > ~/.zfunc/_upgr    # any directory on your $fpath
upgr completions fish > ~/.config/fish/completions/upgr.fish
```

Elvish and PowerShell are supported too.

## Quick start

```console
$ upgr sources         # what upgr found on this machine
$ upgr updates         # what's waiting
$ upgr up --dry-run    # the commands an upgrade would run
$ upgr up              # run them
```

![upgr updates lists what is waiting in every source, then upgr up upgrades them one after another and ends with a summary](assets/readme/cli-upgrade.gif)

Run `upgr` with no arguments to open the app. The first time, a short setup
guide covers the choices that matter: the theme, which sources to use, how to
ask for administrator rights, and whether to check for updates in the
background. Nothing is saved until the last step.

![Discover in the app: one search for firefox finds it in Pacman, the AUR and Flatpak, and installs it](assets/readme/app-discover.gif)

Everyday use from a terminal:

```console
$ upgr s firefox                    # search every source
$ upgr i firefox                    # install it from whichever source has it
$ upgr i flatpak:firefox            # …or say which
$ upgr r firefox                    # remove it, wherever it came from
$ upgr l ffmpeg                     # installed packages matching "ffmpeg"
$ upgr u -m pacman,flatpak          # upgrade only some sources
$ upgr c                            # clear caches and unused dependencies
```

### Installing by name

`upgr i <name>` asks every source for the package at once and keeps the ones
whose name matches, including app ids: `firefox` finds `org.mozilla.firefox`
on Flatpak. If one source has it, upgr uses that source. If several do, it
uses the first one listed in `[install] prefer`, and otherwise shows a
numbered list to choose from:

![upgr search firefox shows results from five sources; upgr install firefox finds it in Pacman and Flatpak, asks which, and installs it with Pacman](assets/readme/cli-install.gif)

Type a number or a source id, or press Enter for the first one. If nothing
has that exact name, upgr shows the closest matches to choose from.
Language registries (Cargo, npm…) and container images have a package for
nearly every word, so upgr only looks at them when no system or app source
has the name, or when you list them in `prefer`.

```toml
[install]
prefer = ["pacman", "flatpak", "aur"]   # best first
always_ask = false                      # true: always show the list
```

Name a source to skip the question: `upgr i flatpak:firefox`, or
`upgr i firefox --from flatpak`. `--ask` shows the list even when your
preferences settle it, and `--yes` takes the first choice. Without a
terminal (in a script), upgr never guesses: it stops and names the sources
that have the package. `upgr r <name>` works the same way, using what's
installed. When several sources have the package, you can remove it from
one of them or from all of them, and nothing is removed until you choose.

## Supported sources

upgr uses whichever of these it finds on your `PATH`. `upgr sources` shows
what was detected and what each one can do.

| Family | Sources (id) |
| --- | --- |
| System | Linux: Pacman (`pacman`), AUR via paru or yay (`aur`), APT (`apt`), DNF (`dnf`), Zypper (`zypper`), apk (`apk`), XBPS (`xbps`)<br>macOS: Software Update (`softwareupdate`), MacPorts (`macports`)<br>Windows: WinGet (`winget`), Chocolatey (`choco`) |
| Apps | Linux: Flatpak (`flatpak`), Snap (`snap`)<br>macOS: Mac App Store via [mas](https://github.com/mas-cli/mas) (`mas`) |
| Containers | Docker (`docker`), Podman (`podman`) |
| Developer tools | Cargo (`cargo`), pipx (`pipx`), uv tools (`uv`), npm (`npm`), rustup (`rustup`), Homebrew (`brew`, Linux and macOS), Scoop (`scoop`, Windows) |
| Your own | [Custom sources](#custom-sources), [programs built from git](#programs-built-from-git) (`git`) and [downloaded releases](assets/config.toml) (`releases`) |

A few sources do more with a helper installed:

- **Pacman** lists updates with `checkupdates` (from `pacman-contrib`) when
  it's available, which checks against a temporary copy of the database
  instead of the live one.
- **Cargo** needs [`cargo-update`](https://crates.io/crates/cargo-update) to
  check for and install updates.
- **Docker and Podman** update by pulling the newest image for each tag you
  have.

## Commands

| Command | Short | What it does |
| --- | --- | --- |
| `upgr` | | Open the app (prints help when there's no display) |
| `upgr install <pkg>...` | `i`, `add` | Install packages, from whichever source has them |
| `upgr remove <pkg>...` | `r`, `rm`, `uninstall` | Remove packages, from whichever source installed them |
| `upgr search <query>` | `s`, `find` | Search every source |
| `upgr list [filter]` | `l`, `ls` | List installed packages |
| `upgr upgrade` | `u`, `up` | Upgrade every enabled source |
| `upgr updates` | `o`, `outdated` | List pending updates without installing them |
| `upgr refresh` | `sync` | Sync package databases |
| `upgr clean` | `c` | Clear caches and unused dependencies |
| `upgr sources` | `managers` | Show every source, whether it's ready, and what it supports |
| `upgr automations` | | Show automations, their last run and their next one |
| `upgr daemon` | | Run in the background (the app starts this for you) |
| `upgr config <action>` | | `init`, `edit`, `check`, `show` or `path` |
| `upgr completions <shell>` | | Print a completion script |
| `upgr gui` | | Open the app |

Options that work with every command:

| Option | What it does |
| --- | --- |
| `-n`, `--dry-run` | Show the commands without running them |
| `-y`, `--yes` | Answer yes to every prompt, and take the first choice when asked for a source |
| `-v`, `--verbose` | Log more to stderr; repeat for more detail |
| `--config <path>` | Use another config file (also `UPGR_CONFIG`) |

Every command that works with packages takes `-m, --from <id,...>` to limit
it to some sources. `updates`, `search`, `list`, `sources` and `automations`
take `--json` for scripting:

```sh
upgr updates --json | jq
```

upgr exits with a non-zero status when something failed. Queries fail only
when every source failed.

## Configuration
Everything can also be changed from Settings in the gui.

The config file is `~/.config/upgr/config.toml` on Linux,
`~/Library/Application Support/upgr/config.toml` on macOS and
`%APPDATA%\upgr\config.toml` on Windows (`upgr config path` prints it).

```console
$ upgr config init     # write a commented file with the defaults
$ upgr config edit     # open it in $EDITOR, then check it
$ upgr config check    # check it for mistakes
$ upgr config show     # print the configuration in effect
```

A small example:

```toml
[general]
escalation = "auto"     # auto, sudo, doas, run0, pkexec or none

[ui]
preset = "dusk"         # midnight, daylight, dusk, forest or paper

[ui.colors]
accent = "#ff8800"

[managers.docker]
upgrade = false         # keep Docker out of `upgr up`

[managers.snap]
enabled = false         # don't use Snap at all
```

[assets/config.toml](assets/config.toml) documents every option.

## Contributing

Bug reports, new sources and pull requests are welcome. See
[CONTRIBUTING.md](CONTRIBUTING.md) to get set up.

Development happens at <https://git.dhopcs.org/riley/upgr>. The
[GitHub repository](https://github.com/dhopcs/upgr) mirrors it in both
directions; open issues and pull requests there.

Release notes are in [CHANGELOG.md](CHANGELOG.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in upgr by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
