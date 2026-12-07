#!/usr/bin/env bash
# Makes .deb and .rpm packages from the Linux release archives in DISTRIB_DIR
# and writes them next to the archives, one of each per architecture.
#
# Usage: linux-packages.sh VERSION DISTRIB_DIR
# Needs nfpm on PATH. Prints the paths of the packages it made.
set -euo pipefail

version=$1
distrib=$(realpath "$2")
config=$(realpath "$(dirname "$0")/nfpm.yaml")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

for target in x86_64 aarch64; do
  mkdir -p "$work/$target"
  tar -xf "$distrib/upgr-$target-unknown-linux-gnu.tar.xz" -C "$work/$target" --strip-components=1
done

# Completions are the same on every architecture, so this machine's build
# writes them for both.
completions=$work/completions
mkdir -p "$completions"
upgr=$work/$(uname -m)/upgr
"$upgr" completions bash > "$completions/upgr.bash"
"$upgr" completions zsh > "$completions/_upgr"
"$upgr" completions fish > "$completions/upgr.fish"

for target in x86_64 aarch64; do
  case $target in
    x86_64) arch=amd64 ;;
    aarch64) arch=arm64 ;;
  esac
  dir=$work/$target
  cp -r "$completions" "$dir/"
  {
    echo "upgr is dual-licensed under the MIT license and the Apache License 2.0;"
    echo "use it under either."
    echo
    cat "$dir/LICENSE-MIT"
    echo
    cat "$dir/LICENSE-APACHE"
  } > "$dir/copyright"
  for packager in deb rpm; do
    (cd "$dir" && ARCH=$arch VERSION=$version nfpm package --config "$config" \
      --packager "$packager" --target "$distrib/") > /dev/null
  done
done
ls "$distrib"/upgr*.deb "$distrib"/upgr*.rpm
