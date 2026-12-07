#!/usr/bin/env bash
# Renders the tapes in demo/tapes with VHS, in upgr's Midnight colors.
#
#   demo/render-terminal.sh               # every tape
#   demo/render-terminal.sh install       # only these
#
# Needs vhs (go install github.com/charmbracelet/vhs@latest), ttyd and ffmpeg.
# Output: assets/readme/cli-<tape>.gif for the README, and
# demo/out/terminal/<tape>.mp4.
set -euo pipefail
cd "$(dirname "$0")/.."

command -v vhs >/dev/null || { echo "vhs not found: go install github.com/charmbracelet/vhs@latest" >&2; exit 1; }
command -v ttyd >/dev/null || { echo "ttyd not found (Arch: pacman -S ttyd)" >&2; exit 1; }
[ -x target/release/upgr ] || cargo build --release

# upgr's own Midnight palette, as a terminal theme. The CLI marks headings in
# cyan, so cyan is the accent here.
MIDNIGHT='{"name":"upgr Midnight","background":"#15171c","foreground":"#e6e8ee","cursor":"#e785ff","selection":"#2d323c","black":"#1d2027","red":"#ef6b6b","green":"#5cc98a","yellow":"#e8b04b","blue":"#6ea8fe","magenta":"#b48efa","cyan":"#e785ff","white":"#c9ced8","brightBlack":"#8b93a3","brightRed":"#f58a8a","brightGreen":"#7fdba4","brightYellow":"#f0c46e","brightBlue":"#93bfff","brightMagenta":"#c9a9fb","brightCyan":"#f0b0ff","brightWhite":"#ffffff"}'

tapes=("$@")
[ ${#tapes[@]} -gt 0 ] || tapes=($(ls demo/tapes | grep -v '^_' | sed 's/\.tape$//'))

out=demo/out/terminal
work=demo/out/.tapes
mkdir -p "$out" "$work" assets/readme
for tape in "${tapes[@]}"; do
    file="$work/$tape.tape"
    {
        echo "Output assets/readme/cli-$tape.gif"
        echo "Output $out/$tape.mp4"
        echo 'Set Shell "bash"'
        echo 'Set FontFamily "JetBrains Mono"'
        echo 'Set FontSize 18'
        echo 'Set LineHeight 1.25'
        echo 'Set Width 1280'
        echo 'Set Height 720'
        echo 'Set Padding 28'
        echo 'Set Framerate 30'
        echo 'Set TypingSpeed 55ms'
        echo 'Set CursorBlink false'
        echo "Set Theme $MIDNIGHT"
        cat "demo/tapes/$tape.tape"
    } >"$file"
    echo "==> $tape"
    vhs -q "$file"
done
echo "Done: assets/readme"
