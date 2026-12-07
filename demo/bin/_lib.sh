# Shared helpers for the fake package managers in demo/bin.
# Nothing here touches the real system: every tool just prints canned output.

# DEMO_SPEED scales every pause: 0.5 is twice as fast, 0 skips them.
pause() {
    [ "${DEMO_SPEED:-1}" = 0 ] && return
    sleep "$(awk -v a="$1" -v s="${DEMO_SPEED:-1}" 'BEGIN { print a * s }')"
}

# Prints stdin line by line, `$1` seconds apart (default 0.04).
stream() {
    while IFS= read -r line; do
        printf '%s\n' "$line"
        pause "${1:-0.04}"
    done
}

# The fakes remember what they did (until demo/env.sh is sourced again), so
# after an upgrade there is nothing left to update.
STATE="${DEMO_SCRATCH:-/tmp/upgr-demo}/state"
mark() { : >"$STATE/$1"; }
marked() { [ -e "$STATE/$1" ]; }
