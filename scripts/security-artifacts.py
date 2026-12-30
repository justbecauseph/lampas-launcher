#!/usr/bin/env python3
"""Generate CycloneDX 1.6 SBOM and SHA256SUMS for release artifacts."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path

WORKSPACE_CRATES = {
    "lampas-launcher-core",
    "lampas-launcher-cli",
    "lampas-launcher-gpui",
    "lampas-music-audio",
}
ARTIFACT_RE = re.compile(r"\.(?:exe|appx|AppImage|tar\.gz)$")


def read_workspace_version(cargo_toml: Path) -> str:
    text = cargo_toml.read_text(encoding="utf-8")
    m = re.search(r'(?ms)\[workspace\.package\].*?^version\s*=\s*"([^"]+)"', text)
    if not m:
        m = re.search(r'(?m)^version\s*=\s*"([^"]+)"', text)
    if not m:
        raise RuntimeError(f"Could not determine version from {cargo_toml}")
    return m.group(1)


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1024 * 1024):
            h.update(chunk)
    return h.hexdigest()


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--artifact-dir", default=None)
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parent.parent
    artifact_dir = Path(args.artifact_dir).resolve() if args.artifact_dir else (repo_root / "release")
    artifact_dir.mkdir(parents=True, exist_ok=True)

    version = read_workspace_version(repo_root / "Cargo.toml")
    commit = subprocess.check_output(
        ["git", "-C", str(repo_root), "rev-parse", "HEAD"], text=True
    ).strip()
    dirty = bool(
        subprocess.check_output(
            ["git", "-C", str(repo_root), "status", "--porcelain"], text=True
        ).strip()
    )

    tag = os.environ.get("GITHUB_REF_NAME") if os.environ.get("GITHUB_REF_TYPE") == "tag" else None
    if tag and tag != f"v{version}":
        raise RuntimeError(f"Release tag {tag} does not match Cargo.toml version {version}")
    gh_sha = os.environ.get("GITHUB_SHA")
    if tag and gh_sha and commit != gh_sha:
        raise RuntimeError("Build checkout does not match workflow SHA")

    meta_raw = subprocess.check_output(
        ["cargo", "metadata", "--manifest-path", str(repo_root / "Cargo.toml"), "--locked", "--format-version", "1"],
        text=True,
        encoding="utf-8",
    )
    meta = json.loads(meta_raw)

    components = []
    seen = set()
    for pkg in meta["packages"]:
        name = pkg["name"]
        if name in WORKSPACE_CRATES:
            continue
        ver = pkg["version"]
        purl = f"pkg:cargo/{name}@{ver}"
        if purl in seen:
            continue
        seen.add(purl)
        components.append(
            {
                "type": "library",
                "name": name,
                "version": ver,
                "purl": purl,
                "bom-ref": purl,
            }
        )
    components.sort(key=lambda c: c["purl"])

    platform = "win32" if sys.platform == "win32" else "linux"
    sbom_name = f"launcher-{platform}.cdx.json"
    sbom_path = artifact_dir / sbom_name

    bom = {
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "name": "lampas-launcher",
                "version": version,
            },
            "properties": [
                {"name": "lampas:commit", "value": commit},
                {"name": "lampas:dirty", "value": "true" if dirty else "false"},
                {"name": "lampas:scope", "value": "All resolved runtime and build dependencies in Cargo.lock"},
            ],
        },
        "components": components,
    }
    sbom_path.write_text(json.dumps(bom, indent=2) + "\n", encoding="utf-8", newline="\n")

    dist_files = sorted(
        p.name for p in artifact_dir.iterdir() if p.is_file() and ARTIFACT_RE.search(p.name)
    )
    if not dist_files:
        raise RuntimeError(f"No distributable artifacts found in {artifact_dir}")

    lines = []
    for name in [*dist_files, sbom_name]:
        if any(ord(ch) < 32 or ch in "\\/\n\r" for ch in name):
            raise RuntimeError(f"Unsafe artifact filename: {name!r}")
        if ARTIFACT_RE.search(name) and f"-{version}-" not in name and name != f"LampasLauncher-Setup-{version}.exe":
            raise RuntimeError(f"Unexpected artifact version: {name}")
        lines.append(f"{sha256_file(artifact_dir / name)}  {name}")

    sums_path = artifact_dir / f"SHA256SUMS-{platform}.txt"
    sums_path.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")

    print(
        f"Generated {len(components)} SBOM components and {len(lines)} SHA-256 checksums at commit {commit}"
        + (" (dirty working tree)." if dirty else ".")
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
