# Demo recordings

Scripted, repeatable recordings of upgr for the README: terminal clips made
with [VHS](https://github.com/charmbracelet/vhs) and GUI clips recorded
offscreen from the real app. Nothing touches your system: upgr runs against a
fake one.

```console
$ demo/render-terminal.sh      # assets/readme/cli-<tape>.gif
$ demo/render-gui.sh           # assets/readme/app-<scene>.gif
```

Both write the README's GIFs in place, and full-resolution MP4s (plus PNG
stills of the app) to `demo/out/`. Both take names to render only some
(`demo/render-gui.sh discover`).

## The fake system

`. demo/env.sh` enters it. `PATH` holds only `demo/bin` and a few basic
tools, so upgr detects six sources (pacman with checkupdates, paru, Flatpak,
Cargo with cargo-update, npm, rustup). Each is a small `sh` script that
prints canned output in the format upgr parses (Firefox is not
installed yet, so there is something to install), with short pauses so upgrades
stream like the real thing. `HOME` and the XDG dirs point at a scratch dir
(`$TMPDIR/upgr-demo`).

- The fakes remember what they did until `env.sh` is sourced again, so after
  an upgrade there are no updates left, and an installed Flatpak shows up in
  the installed list.
- `DEMO_SPEED` scales every pause (`0.5` is twice as fast, `0` skips them).
  The GUI recorder uses `0.6`.
- `DEMO_SCENARIO=locked` makes `pacman -Syu` fail on a locked database, and
  `DEMO_SCENARIO=offline` makes `flatpak update` fail to reach Flathub.

## Terminal: `tapes/`

Each `.tape` is a VHS script (type this, wait, press Enter). The script
wraps it with shared settings: 1280x720 in upgr's Midnight colors. Tapes run
the fakes at `DEMO_SPEED=0.7`.

Needs `vhs` (`go install github.com/charmbracelet/vhs@latest`), `ttyd`, `ffmpeg`
and the JetBrains Mono font.

## GUI: `gui/`

A small crate, kept out of upgr's dependency tree, that runs the real `App`
in [egui_kittest](https://docs.rs/egui_kittest) and renders every frame with
wgpu. Each scene in `gui/src/scenes.rs` is a script: glide the pointer to a
widget (found by its accessible label), click, type, wait for something to
appear. A large pointer with a halo and click ripples is painted on top.
The window is 1280x720, and frames go straight to ffmpeg at 2× scale and
30 fps. Time is paced to the
wall clock, so the fakes' output arrives on video when it would for a person.

```console
$ demo/gui/target/release/upgr-demo-gui --list
```

When a scene can't find a widget, the error lists every label on screen. The
`probe` scene saves a still of each page with its labels, for writing new
scenes.
