# Source this to enter the demo environment: a fake system whose package
# managers (demo/bin) print canned output, so recordings are safe and repeatable.
#
#   . demo/env.sh
#
# PATH holds only the fakes and a handful of basic tools, so upgr cannot see
# (or run) any real package manager. HOME and the XDG dirs point at a scratch
# directory so nothing reads or writes your real config, state or sockets.

DEMO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" && pwd)"
DEMO_ROOT="$(dirname "$DEMO_DIR")"
DEMO_SCRATCH="${DEMO_SCRATCH:-${TMPDIR:-/tmp}/upgr-demo}"
export DEMO_DIR DEMO_SCRATCH

rm -rf "$DEMO_SCRATCH/state"
mkdir -p "$DEMO_SCRATCH/sysbin" "$DEMO_SCRATCH/home" "$DEMO_SCRATCH/runtime" "$DEMO_SCRATCH/state"
chmod 700 "$DEMO_SCRATCH/runtime"
for tool in sh bash sleep cat dirname clear tput env ls head ffmpeg awk; do
    real="$(command -v "$tool")" && ln -sf "$real" "$DEMO_SCRATCH/sysbin/$tool"
done
upgr_bin="${UPGR_BIN:-$DEMO_ROOT/target/release/upgr}"
[ -x "$upgr_bin" ] && ln -sf "$upgr_bin" "$DEMO_SCRATCH/sysbin/upgr"

export PATH="$DEMO_DIR/bin:$DEMO_SCRATCH/sysbin"
export HOME="$DEMO_SCRATCH/home"
export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share"
export XDG_STATE_HOME="$HOME/.local/state" XDG_CACHE_HOME="$HOME/.cache"
export XDG_RUNTIME_DIR="$DEMO_SCRATCH/runtime"
export UPGR_CONFIG="$DEMO_DIR/config.toml"
unset NPM_CONFIG_PREFIX npm_config_prefix

# A short prompt for recordings.
PS1='\[\e[38;5;110m\]~\[\e[0m\] \[\e[1;38;5;141m\]❯\[\e[0m\] '
