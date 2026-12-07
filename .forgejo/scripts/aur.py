#!/usr/bin/env python3
"""Writes the AUR packages of a release: a PKGBUILD and .SRCINFO for each.

Usage: aur.py VERSION DISTRIB_DIR SOURCE_ARCHIVE OUT_DIR

  upgr-bin  installs the release's Linux archives, found in DISTRIB_DIR
  upgr      builds SOURCE_ARCHIVE, the tag's source archive from Forgejo

Each is written to OUT_DIR/<name>/. Checksums are taken from the files
given, so they must be the very files the release serves. Only the standard
library is used.
"""

import hashlib
import pathlib
import string
import sys
import tarfile

URL = "https://git.dhopcs.org/riley/upgr"
DESCRIPTION = (
    "One frontend for every package manager: upgrade, search, install and remove "
    "from a CLI or a GUI"
)
ARCHES = ["x86_64", "aarch64"]
# The app loads these when it opens, rather than linking them.
DEPENDS = [
    "gcc-libs",
    "glibc",
    "libglvnd",
    "libx11",
    "libxcursor",
    "libxi",
    "libxkbcommon",
    "libxkbcommon-x11",
    "libxrandr",
    "wayland",
]
OPTDEPENDS = [
    "paru: AUR packages",
    "yay: AUR packages, when paru isn't installed",
    "xdg-desktop-portal: choosing a directory in the app",
]

# The order makepkg --printsrcinfo writes the fields in.
SRCINFO_ORDER = [
    "pkgdesc", "pkgver", "pkgrel", "url", "arch", "license", "makedepends",
    "depends", "optdepends", "provides", "conflicts", "options", "source",
    "sha256sums",
]
PKGBUILD_ORDER = [
    "pkgname", "pkgver", "pkgrel", "pkgdesc", "arch", "url", "license", "depends",
    "makedepends", "optdepends", "provides", "conflicts", "options", "source",
    "sha256sums",
]


def sha256(path: pathlib.Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def install(upgr: str, desktop: str) -> str:
    """The package() lines both packages share, given where their files are."""
    return f"""\
  install -Dm755 {upgr} "$pkgdir/usr/bin/upgr"
  install -Dm644 {desktop} -t "$pkgdir/usr/share/applications/"
  install -Dm644 LICENSE-MIT LICENSE-APACHE -t "$pkgdir/usr/share/licenses/$pkgname/"
  {upgr} completions bash | install -Dm644 /dev/stdin "$pkgdir/usr/share/bash-completion/completions/upgr"
  {upgr} completions zsh | install -Dm644 /dev/stdin "$pkgdir/usr/share/zsh/site-functions/_upgr"
  {upgr} completions fish | install -Dm644 /dev/stdin "$pkgdir/usr/share/fish/vendor_completions.d/upgr.fish"
"""


def binary_package(version: str, distrib: pathlib.Path) -> tuple[dict, str]:
    fields = {
        "pkgname": "upgr-bin",
        "pkgver": version,
        "pkgrel": "1",
        "pkgdesc": DESCRIPTION,
        "arch": ARCHES,
        "url": URL,
        "license": ["MIT OR Apache-2.0"],
        "depends": DEPENDS,
        "optdepends": OPTDEPENDS,
        "provides": ["upgr"],
        "conflicts": ["upgr"],
        "options": ["!debug"],
    }
    for arch in ARCHES:
        archive = f"upgr-{arch}-unknown-linux-gnu.tar.xz"
        fields[f"source_{arch}"] = [
            f"upgr-$pkgver-{arch}.tar.xz::$url/releases/download/v$pkgver/{archive}"
        ]
        fields[f"sha256sums_{arch}"] = [sha256(distrib / archive)]
    body = f"""\
package() {{
  cd "upgr-$CARCH-unknown-linux-gnu"
{install("./upgr", "upgr.desktop")}}}
"""
    return fields, body


def source_package(version: str, archive: pathlib.Path) -> tuple[dict, str]:
    with tarfile.open(archive) as tar:
        top = tar.getnames()[0].split("/")[0]
    fields = {
        "pkgname": "upgr",
        "pkgver": version,
        "pkgrel": "1",
        "pkgdesc": DESCRIPTION,
        "arch": ARCHES,
        "url": URL,
        "license": ["MIT OR Apache-2.0"],
        "depends": DEPENDS,
        "makedepends": ["cargo"],
        "optdepends": OPTDEPENDS,
        "source": ["upgr-$pkgver.tar.gz::$url/archive/v$pkgver.tar.gz"],
        "sha256sums": [sha256(archive)],
    }
    # Arch's Rust package guidelines: fetch first, then build offline.
    body = f"""\
prepare() {{
  cd {top}
  export RUSTUP_TOOLCHAIN=stable
  cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}}

build() {{
  cd {top}
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR=target
  cargo build --frozen --release
}}

package() {{
  cd {top}
{install("target/release/upgr", "assets/upgr.desktop")}}}
"""
    return fields, body


def ordered(fields: dict, order: list[str]) -> list[str]:
    """Field names in `order`, each followed by its per-architecture forms."""
    keys = [key for key in order if key in fields]
    for arch in ARCHES:
        keys += [f"{key}_{arch}" for key in order if f"{key}_{arch}" in fields]
    return keys


def quoted(value: str) -> str:
    """`value` in double quotes, so `$pkgver` and friends still expand."""
    for char in '\\"`':
        value = value.replace(char, "\\" + char)
    return f'"{value}"'


def pkgbuild(fields: dict, body: str) -> str:
    lines = [
        "# Maintainer: Riley Thompson",
        "# Written by upgr's release workflow (.forgejo/scripts/aur.py) for each release.",
        "",
    ]
    for key in ordered(fields, PKGBUILD_ORDER):
        value = fields[key]
        if isinstance(value, str):
            lines.append(f"{key}={quoted(value)}")
        elif len(line := f"{key}=({' '.join(map(quoted, value))})") <= 80:
            lines.append(line)
        else:
            lines.append(f"{key}=(")
            lines += [f"  {quoted(item)}" for item in value]
            lines.append(")")
    return "\n".join(lines) + "\n\n" + body


def srcinfo(fields: dict) -> str:
    expand = {"pkgver": fields["pkgver"], "url": fields["url"]}
    lines = [f"pkgbase = {fields['pkgname']}"]
    for key in ordered(fields, SRCINFO_ORDER):
        value = fields[key]
        for item in [value] if isinstance(value, str) else value:
            lines.append(f"\t{key} = {string.Template(item).substitute(expand)}")
    lines += ["", f"pkgname = {fields['pkgname']}", ""]
    return "\n".join(lines)


def main() -> None:
    version = sys.argv[1]
    distrib, archive, out = map(pathlib.Path, sys.argv[2:5])
    for fields, body in [binary_package(version, distrib), source_package(version, archive)]:
        directory = out / fields["pkgname"]
        directory.mkdir(parents=True, exist_ok=True)
        (directory / "PKGBUILD").write_text(pkgbuild(fields, body))
        (directory / ".SRCINFO").write_text(srcinfo(fields))
        print(directory)


if __name__ == "__main__":
    main()
