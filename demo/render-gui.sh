#!/usr/bin/env bash
# Records the scripted GUI scenes (demo/gui) offscreen and encodes them.
#
#   demo/render-gui.sh                    # every scene
#   demo/render-gui.sh discover           # only these
#
# Output: assets/readme/app-<scene>.gif for the README, and
# demo/out/gui/<scene>.mp4 plus PNG stills at 2x.
# Needs ffmpeg and a GPU (or Mesa's lavapipe) for wgpu.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --release --quiet
cargo build --release --quiet --manifest-path demo/gui/Cargo.toml
recorder="$PWD/demo/gui/target/release/upgr-demo-gui"

scenes=("$@")
[ ${#scenes[@]} -gt 0 ] || scenes=($("$recorder" --list | awk '$1 != "probe" {print $1}'))
out=demo/out/gui
mkdir -p "$out" assets/readme

for scene in "${scenes[@]}"; do
    (
        . demo/env.sh
        export DEMO_SPEED="${DEMO_SPEED:-0.6}"
        "$recorder" "$scene" --out "$out"
    )
    # probe is for writing scenes, not for the README.
    [ "$scene" = probe ] && continue
    # The GIF is the window at 1x: 20 fps, one shared palette.
    ffmpeg -loglevel error -y -i "$out/$scene.mp4" -vf \
        "fps=20,scale=1280:-1:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=sierra2_4a" \
        "assets/readme/app-$scene.gif"
done
echo "Done: assets/readme"
