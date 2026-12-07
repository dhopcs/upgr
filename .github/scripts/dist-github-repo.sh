#!/usr/bin/env bash
# Points dist at the GitHub mirror for this checkout's build.
#
# The installers dist makes download from the release's hosting, and dist
# only knows GitHub releases; it refuses other `repository` URLs outright.
# Releases are mirrored there with every asset, so the build works on a
# copy of Cargo.toml that names the mirror. Never commit the result.
set -euo pipefail
cd "$(dirname "$0")/../.."
sed -i.orig 's|^repository = .*|repository = "https://github.com/dhopcs/upgr"|' Cargo.toml
rm -f Cargo.toml.orig
grep '^repository = ' Cargo.toml
