#!/usr/bin/env python3
"""Writes package manager manifests for a release, from its built files.

Usage: package-manifests.py VERSION DISTRIB_DIR OUT_DIR

DISTRIB_DIR holds the release's archives and installers. Written to OUT_DIR:

  upgr.json                     Scoop manifest, for a bucket
  upgr-cask.rb                  Homebrew cask for upgr.app (the formula,
                                upgr.rb, comes from dist)
  upgr-winget-manifests.zip     manifests/d/dhopcs/upgr/VERSION/*.yaml,
                                ready for a pull request to winget-pkgs

The release workflow puts the cask in the tap; a Scoop bucket and winget-pkgs
are left to their maintainers.
Only the standard library is used. ProductCodes are read from the MSIs with
msiinfo (msitools) when it is installed.
"""

import datetime
import hashlib
import io
import json
import pathlib
import re
import subprocess
import sys
import tomllib
import zipfile

GITHUB = "dhopcs/upgr"
WINGET_ID = "dhopcs.upgr"
BUNDLE_ID = "org.dhopcs.upgr"
WINDOWS = {"x64": "x86_64-pc-windows-msvc", "arm64": "aarch64-pc-windows-msvc"}
SCOOP_ARCH = {"x64": "64bit", "arm64": "arm64"}
DMG = "upgr-universal-apple-darwin.dmg"


def sha256(path: pathlib.Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def url(version: str, name: str) -> str:
    return f"https://github.com/{GITHUB}/releases/download/v{version}/{name}"


def zip_dir(path: pathlib.Path) -> str | None:
    """The directory upgr.exe is in, inside the archive, if not at its root."""
    with zipfile.ZipFile(path) as archive:
        for name in archive.namelist():
            if name.rsplit("/", 1)[-1] == "upgr.exe":
                return name.rpartition("/")[0] or None
    raise SystemExit(f"{path.name} has no upgr.exe")


def product_code(msi: pathlib.Path) -> str | None:
    try:
        properties = subprocess.run(
            ["msiinfo", "export", str(msi), "Property"],
            check=True, capture_output=True, text=True,
        ).stdout
    except (OSError, subprocess.CalledProcessError):
        return None
    match = re.search(r"^ProductCode\t(\{[0-9A-Fa-f-]+\})", properties, re.M)
    return match.group(1) if match else None


def scoop(version: str, package: dict, distrib: pathlib.Path) -> str:
    architecture, autoupdate = {}, {}
    for arch, triple in WINDOWS.items():
        archive = distrib / f"upgr-{triple}.zip"
        entry = {"url": url(version, archive.name), "hash": sha256(archive)}
        update = {"url": url("$version", archive.name)}
        if directory := zip_dir(archive):
            entry["extract_dir"] = update["extract_dir"] = directory
        architecture[SCOOP_ARCH[arch]] = entry
        autoupdate[SCOOP_ARCH[arch]] = update
    manifest = {
        "version": version,
        "description": package["description"],
        "homepage": package["homepage"],
        "license": "MIT|Apache-2.0",
        "architecture": architecture,
        "bin": "upgr.exe",
        # The Start menu entry opens the app without a console window.
        "shortcuts": [["upgrw.exe", "upgr"]],
        "checkver": {"github": f"https://github.com/{GITHUB}"},
        "autoupdate": {"architecture": autoupdate},
    }
    return json.dumps(manifest, indent=4) + "\n"


def cask(version: str, package: dict, distrib: pathlib.Path) -> str:
    dmg_url = url(version, DMG).replace(f"v{version}", "v#{version}")
    return f'''cask "upgr" do
  version "{version}"
  sha256 "{sha256(distrib / DMG)}"

  url "{dmg_url}"
  name "upgr"
  desc "{package["description"]}"
  homepage "{package["homepage"]}"

  depends_on macos: ">= :big_sur"
  conflicts_with formula: "upgr"

  app "upgr.app"
  binary "#{{appdir}}/upgr.app/Contents/MacOS/upgr"

  uninstall launchctl: "{BUNDLE_ID}",
            quit:      "{BUNDLE_ID}"

  zap trash: [
    "~/Library/Application Support/upgr",
    "~/Library/LaunchAgents/{BUNDLE_ID}.plist",
  ]
end
'''


def yaml_field(key: str, value, indent: str = "") -> str:
    if isinstance(value, list):
        return f"{key}:" + "".join(f"\n{indent}- {yaml_value(item)}" for item in value)
    return f"{key}: {yaml_value(value)}"


def yaml_value(value) -> str:
    text = str(value)
    if re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9 ._:/@+-]*", text) and ": " not in text:
        return text
    return "'" + text.replace("'", "''") + "'"


def yaml(kind: str, fields: dict) -> str:
    lines = [f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.{kind}.1.6.0.schema.json", ""]
    for key, value in fields.items():
        if key == "Installers":
            lines.append("Installers:")
            for installer in value:
                first = True
                for k, v in installer.items():
                    lines.append(("- " if first else "  ") + yaml_field(k, v, "  "))
                    first = False
        else:
            lines.append(yaml_field(key, value))
    lines += [f"ManifestType: {kind}", "ManifestVersion: 1.6.0", ""]
    return "\n".join(lines)


def winget(version: str, package: dict, distrib: pathlib.Path) -> bytes:
    common = {"PackageIdentifier": WINGET_ID, "PackageVersion": version}
    installers = []
    for arch, triple in WINDOWS.items():
        msi = distrib / f"upgr-{triple}.msi"
        installer = {
            "Architecture": arch,
            "InstallerUrl": url(version, msi.name),
            "InstallerSha256": sha256(msi).upper(),
        }
        if code := product_code(msi):
            installer["ProductCode"] = code
        installers.append(installer)
    files = {
        f"{WINGET_ID}.yaml": yaml("version", {**common, "DefaultLocale": "en-US"}),
        f"{WINGET_ID}.installer.yaml": yaml("installer", {
            **common,
            "InstallerType": "wix",
            "Scope": "machine",
            "InstallModes": ["interactive", "silent", "silentWithProgress"],
            "UpgradeBehavior": "install",
            "Commands": ["upgr"],
            "ReleaseDate": datetime.date.today().isoformat(),
            "Installers": installers,
        }),
        f"{WINGET_ID}.locale.en-US.yaml": yaml("defaultLocale", {
            **common,
            "PackageLocale": "en-US",
            "Publisher": "dhopcs",
            "PublisherUrl": f"https://github.com/{GITHUB.split('/')[0]}",
            "PackageName": "upgr",
            "PackageUrl": package["homepage"],
            "License": "MIT OR Apache-2.0",
            "LicenseUrl": f"https://github.com/{GITHUB}/blob/v{version}/LICENSE-MIT",
            "ShortDescription": package["description"],
            "Tags": ["package-manager", "updates", "winget", "scoop", "chocolatey"],
            "ReleaseNotesUrl": f"https://github.com/{GITHUB}/releases/tag/v{version}",
        }),
    }
    buffer = io.BytesIO()
    directory = f"manifests/{WINGET_ID[0]}/{WINGET_ID.replace('.', '/')}/{version}"
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, text in files.items():
            archive.writestr(f"{directory}/{name}", text)
    return buffer.getvalue()


def main() -> None:
    version, distrib, out = sys.argv[1], pathlib.Path(sys.argv[2]), pathlib.Path(sys.argv[3])
    root = pathlib.Path(__file__).resolve().parents[2]
    package = tomllib.loads((root / "Cargo.toml").read_text())["package"]
    # Releases up to 0.1.0 have no homepage in Cargo.toml.
    package.setdefault("homepage", package["repository"])
    out.mkdir(parents=True, exist_ok=True)
    (out / "upgr.json").write_text(scoop(version, package, distrib))
    (out / "upgr-cask.rb").write_text(cask(version, package, distrib))
    (out / "upgr-winget-manifests.zip").write_bytes(winget(version, package, distrib))
    for name in ("upgr.json", "upgr-cask.rb", "upgr-winget-manifests.zip"):
        print(out / name)


if __name__ == "__main__":
    main()
