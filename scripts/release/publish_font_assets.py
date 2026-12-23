#!/usr/bin/env python3
# Copyright (C) 2026 AnalyseDeCircuit
# SPDX-License-Identifier: GPL-3.0-only
"""Build and publish the immutable on-demand font artifacts named by the app manifest.

The native binary pins the decoded SFNT digest of every downloadable face in
`crates/app/oxideterm-font-assets/src/manifest.rs`. This script reads that
manifest, verifies the repository font files still match it, compresses each
face, and confirms the produced artifact decodes back to the pinned digest. A
mismatch aborts the release instead of publishing bytes the app would reject.

`--upload` publishes the artifacts to the manifest release tag and refuses to
overwrite a different payload, because installed clients cache bytes by tag.
`--verify-published` re-downloads that tag and checks it against the manifest,
so a build can never ship a binary whose fonts are missing or corrupt.

Changing a font requires a new manifest tag (for example `assets-v2`); the old
tag must stay published so existing installs keep working.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT_DIR = Path(__file__).resolve().parents[2]
MANIFEST_PATH = (
    ROOT_DIR / "crates" / "app" / "oxideterm-font-assets" / "src" / "manifest.rs"
)
FONT_ROOT = ROOT_DIR / "crates" / "app" / "oxideterm-gpui-app" / "resources" / "fonts"
COMPRESSION_LEVEL = "19"

TAG_PATTERN = re.compile(r'pub const MANIFEST_TAG: &str = "(?P<tag>[^"]+)";')
ASSET_PATTERN = re.compile(
    r"pub const \w+: FontAsset = FontAsset \{\s*"
    r'family: "(?P<family>[^"]+)",\s*'
    r'file_name: "(?P<file_name>[^"]+)",\s*'
    r'font_sha256: "(?P<sha256>[0-9a-f]{64})",\s*'
    r"font_bytes: (?P<bytes>[0-9_]+),\s*\}",
    re.MULTILINE,
)


def read_manifest() -> tuple[str, list[dict[str, object]]]:
    text = MANIFEST_PATH.read_text(encoding="utf-8")
    tag_match = TAG_PATTERN.search(text)
    if tag_match is None:
        raise SystemExit(f"No manifest tag found in {MANIFEST_PATH}")
    assets = [match.groupdict() for match in ASSET_PATTERN.finditer(text)]
    if not assets:
        raise SystemExit(f"No font assets found in {MANIFEST_PATH}")
    for asset in assets:
        asset["bytes"] = int(str(asset["bytes"]).replace("_", ""))
    return tag_match.group("tag"), assets


def remote_name(asset: dict[str, object]) -> str:
    return f"{asset['file_name']}.zst"


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def run(cmd: list[str], **kwargs) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, capture_output=True, text=True, **kwargs)


def require_zstd_cli() -> str:
    found = shutil.which("zstd")
    if not found:
        raise SystemExit("The 'zstd' CLI is required to publish font assets.")
    return found


def decode(asset: dict[str, object], compressed: Path, workdir: Path) -> bytes:
    """Decodes an artifact and checks it against the pinned SFNT digest."""
    output = workdir / str(asset["file_name"])
    result = run(["zstd", "-d", "-f", "--no-progress", str(compressed), "-o", str(output)])
    if result.returncode != 0:
        raise SystemExit(f"{compressed.name} could not be decoded: {result.stderr.strip()}")
    decoded = output.read_bytes()
    if len(decoded) != asset["bytes"] or sha256_hex(decoded) != asset["sha256"]:
        raise SystemExit(f"{compressed.name} does not decode to the pinned font")
    return decoded


def build_artifacts(assets: list[dict[str, object]], output: Path) -> None:
    require_zstd_cli()
    if output.exists():
        shutil.rmtree(output)
    output.mkdir(parents=True)
    with tempfile.TemporaryDirectory(prefix="font-assets-decode-") as tmpdir:
        workdir = Path(tmpdir)
        for asset in assets:
            source = FONT_ROOT / str(asset["family"]) / str(asset["file_name"])
            if not source.is_file():
                raise SystemExit(f"Missing repository font {source}")
            original = source.read_bytes()
            if len(original) != asset["bytes"]:
                raise SystemExit(
                    f"{source} is {len(original)} bytes but the manifest pins {asset['bytes']}"
                )
            digest = sha256_hex(original)
            if digest != asset["sha256"]:
                raise SystemExit(
                    f"{source} hashes to {digest} but the manifest pins {asset['sha256']}"
                )

            artifact = output / remote_name(asset)
            # The file argument lets zstd record the decoded size in the frame
            # header, which the application requires before decompressing.
            result = run([
                "zstd", f"-{COMPRESSION_LEVEL}", "-f", "--no-progress",
                str(source), "-o", str(artifact),
            ])
            if result.returncode != 0:
                raise SystemExit(f"failed to compress {source}: {result.stderr.strip()}")
            decode(asset, artifact, workdir)
            print(f"built {artifact.name}: {artifact.stat().st_size} B (sfnt {len(original)} B)")


def released_assets(tag: str, repo: str) -> dict[str, int] | None:
    """Returns the published asset sizes, or None when the release is missing."""
    result = run(["gh", "release", "view", tag, "-R", repo, "--json", "assets"])
    if result.returncode != 0:
        return None
    return {asset["name"]: asset["size"] for asset in json.loads(result.stdout)["assets"]}


def download_published(tag: str, repo: str, name: str, directory: Path) -> Path:
    result = run([
        "gh", "release", "download", tag, "-R", repo, "-p", name, "-D", str(directory), "--clobber",
    ])
    if result.returncode != 0:
        raise SystemExit(f"failed to download {tag}/{name}: {result.stderr.strip()}")
    return directory / name


def upload(tag: str, repo: str, assets: list[dict[str, object]], build_dir: Path) -> None:
    published = released_assets(tag, repo)
    if published is None:
        # Asset releases carry no installers, so the tag needs an explicit target.
        result = run([
            "gh", "release", "create", tag, "-R", repo, "--target", "main",
            "--title", f"OxideTerm font assets {tag}",
            "--notes", "Immutable terminal font artifacts fetched on demand by the app.",
        ])
        if result.returncode != 0:
            raise SystemExit(f"failed to create {tag}: {result.stderr.strip()}")
        published = {}
    with tempfile.TemporaryDirectory(prefix="font-assets-verify-") as tmpdir:
        workdir = Path(tmpdir)
        for asset in assets:
            name = remote_name(asset)
            local = build_dir / name
            if name in published:
                existing = download_published(tag, repo, name, workdir)
                if sha256_hex(existing.read_bytes()) != sha256_hex(local.read_bytes()):
                    raise SystemExit(
                        f"{tag}/{name} already exists with different bytes; "
                        "publish the new fonts under a new manifest tag"
                    )
                decode(asset, existing, workdir)
                print(f"kept {name}")
                continue
            decode(asset, local, workdir)
            result = run(["gh", "release", "upload", tag, "-R", repo, str(local)])
            if result.returncode != 0:
                raise SystemExit(f"failed to upload {name}: {result.stderr.strip()}")
            print(f"uploaded {name}")


def verify_published(tag: str, repo: str, assets: list[dict[str, object]]) -> None:
    published = released_assets(tag, repo)
    if published is None:
        raise SystemExit(
            f"Font asset release {tag} is missing; publish it before building the app."
        )
    with tempfile.TemporaryDirectory(prefix="font-assets-verify-") as tmpdir:
        workdir = Path(tmpdir)
        for asset in assets:
            name = remote_name(asset)
            if name not in published:
                raise SystemExit(f"Font asset release {tag} is missing {name}")
            path = download_published(tag, repo, name, workdir)
            decode(asset, path, workdir)
            print(f"verified {tag}/{name}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--output",
        type=Path,
        default=ROOT_DIR / "dist-font-assets",
        help="Directory receiving the compressed artifacts",
    )
    parser.add_argument(
        "--upload",
        action="store_true",
        help="Publish the built artifacts to the manifest release tag",
    )
    parser.add_argument(
        "--verify-published",
        action="store_true",
        help="Check the manifest release tag still serves usable artifacts",
    )
    parser.add_argument("--repo", default="AnalyseDeCircuit/oxideterm")
    args = parser.parse_args()

    tag, assets = read_manifest()
    if args.verify_published:
        verify_published(tag, args.repo, assets)
        return 0

    build_artifacts(assets, args.output)
    if args.upload:
        upload(tag, args.repo, assets, args.output)
        # Re-read the release so a partially failed upload can never ship installers.
        verify_published(tag, args.repo, assets)
    return 0


if __name__ == "__main__":
    sys.exit(main())
