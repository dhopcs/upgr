#!/usr/bin/env python3
"""Describes archives built elsewhere to dist, checksums included.

Usage: dist-manifests.py TAG DISTRIB_DIR TARGET...

The release's archives are built on several machines: Linux on Forgejo,
macOS and Windows on GitHub. dist builds the installers, the Homebrew
formula and sha256.sum (`dist build --artifacts=global`) from the manifests
its local builds leave in target/distrib, which don't travel with the
archives. This writes them again, one `<target>-dist-manifest.json` per
target, from `dist manifest` and the archives themselves.
"""

import hashlib
import json
import pathlib
import subprocess
import sys


def main() -> None:
    tag, distrib, targets = sys.argv[1], pathlib.Path(sys.argv[2]), sys.argv[3:]
    for target in targets:
        manifest = json.loads(
            subprocess.run(
                ["dist", "manifest", f"--tag={tag}", "--artifacts=local",
                 f"--target={target}", "--output-format=json"],
                check=True, capture_output=True, text=True,
            ).stdout
        )
        for name, artifact in manifest["artifacts"].items():
            if artifact.get("kind") not in ("executable-zip", "installer"):
                continue
            path = distrib / name
            if not path.exists():
                if artifact.get("kind") == "executable-zip":
                    raise SystemExit(f"missing {path}")
                continue
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            artifact["checksums"] = {"sha256": digest}
            (distrib / f"{name}.sha256").write_text(f"{digest} *{name}\n")
        out = distrib / f"{target}-dist-manifest.json"
        out.write_text(json.dumps(manifest))
        print(out)


if __name__ == "__main__":
    main()
