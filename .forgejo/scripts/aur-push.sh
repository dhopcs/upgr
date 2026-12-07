#!/usr/bin/env bash
# Pushes AUR packages written by aur.py, one commit each, skipping any that
# haven't changed. A package that doesn't exist on the AUR yet is created.
#
# Usage: aur-push.sh PACKAGE_DIR...
# Env:   AUR_SSH_KEY  private key of the AUR account that maintains them
set -euo pipefail

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

printf '%s\n' "$AUR_SSH_KEY" > "$work/key"
chmod 600 "$work/key"
# The key the AUR publishes on https://aur.archlinux.org (SHA256:RFzBCUItH9LZS0cKB5UE6ceAYhBD5C8GeOBip8Z11+4).
echo "aur.archlinux.org ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEuBKrPzbawxA/k2g6NcyV5jmqwJ2s+zpgZGZ7tpLIcN" > "$work/known_hosts"
export GIT_SSH_COMMAND="ssh -i $work/key -o IdentitiesOnly=yes -o UserKnownHostsFile=$work/known_hosts -o StrictHostKeyChecking=yes"

for dir in "$@"; do
  name=$(basename "$dir")
  repo=$work/$name
  # A new package clones as an empty repository, with a warning saying so.
  git clone -q "ssh://aur@aur.archlinux.org/$name.git" "$repo"
  cp "$dir/PKGBUILD" "$dir/.SRCINFO" "$repo/"
  git -C "$repo" add PKGBUILD .SRCINFO
  if git -C "$repo" diff --cached --quiet; then
    echo "$name: already up to date"
    continue
  fi
  version=$(sed -n 's/^\tpkgver = //p' "$dir/.SRCINFO")
  git -C "$repo" -c user.name="upgr release" -c user.email="release@noreply.invalid" \
    commit -q -m "Update to $version"
  git -C "$repo" push -q origin HEAD:master
  echo "$name: pushed $version"
done
