#!/usr/bin/env python3
# Copyright (C) 2026 AnalyseDeCircuit
# SPDX-License-Identifier: GPL-3.0-only
"""Mirror an immutable asset-only GitHub Release tag to AtomGit Releases.

The application fetches terminal fonts from `<tag>/<file>` on both release
channels, so the mirror must hold exactly the same bytes as GitHub. Unlike a
versioned release an asset tag has no `latest.json` or `sha256sums.txt`: every
attachment is the payload, and the tag is never rewritten.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import urllib.parse

from sync_atomgit_release import (
    TEMPORARY_FAILURE,
    PermanentMirrorError,
    RetryableMirrorError,
    atomgit_http,
    attachment_names,
    download_github_asset,
    read_release,
    upload_asset_to_atomgit,
    verify_assets,
)


def github_tag_assets(gh_repo: str, tag: str) -> dict[str, int]:
    result = subprocess.run(
        ["gh", "release", "view", tag, "-R", gh_repo, "--json", "assets"],
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        raise SystemExit(f"GitHub asset release {tag} is missing: {result.stderr.strip()}")
    assets = json.loads(result.stdout)["assets"]
    if not assets:
        raise SystemExit(f"GitHub asset release {tag} has no attachments.")
    return {asset["name"]: asset["size"] for asset in assets}


def main() -> None:
    tag = os.environ["ASSET_TAG"].strip()
    token = os.environ["ATOMGIT_TOKEN"].strip()
    gh_repo = os.environ["GH_REPO"]
    owner = os.environ["ATOMGIT_OWNER"]
    repo = os.environ["ATOMGIT_REPO"]
    api_base = f"https://api.atomgit.com/api/v5/repos/{owner}/{repo}"

    if not tag or not token:
        raise SystemExit("ASSET_TAG and ATOMGIT_TOKEN are required.")

    by_name = github_tag_assets(gh_repo, tag)
    print(f"GitHub asset release {tag}: {len(by_name)} attachments.")

    status, me = atomgit_http(token, "https://api.atomgit.com/api/v5/user", method="GET")
    if status != 200 or not isinstance(me, dict):
        raise SystemExit(f"ATOMGIT_TOKEN was rejected by AtomGit (HTTP {status}).")

    existing = read_release(token, api_base, tag)
    if existing is None:
        create_payload = {
            "tag_name": tag,
            # Asset tags are not release channels, so keep them out of the
            # updater's /latest and release-status views.
            "target_commitish": "main",
            "name": f"OxideTerm assets {tag}",
            "body": "Immutable font artifacts fetched on demand by the app.",
            "release_status": "pre",
        }
        status, created = atomgit_http(
            token, f"{api_base}/releases", method="POST", payload=create_payload
        )
        if status not in (200, 201):
            raise SystemExit(f"Failed to create AtomGit asset release {tag} (HTTP {status})")
        existing = created if isinstance(created, dict) else {}
        print(f"Created AtomGit asset release {tag}.")

    encoded_tag = urllib.parse.quote(tag, safe="")
    already = attachment_names(existing)
    unexpected = already - by_name.keys()
    if unexpected:
        raise SystemExit(
            f"AtomGit asset release {tag} holds files this tag never published: "
            f"{', '.join(sorted(unexpected))}"
        )

    failures: list[tuple[str, Exception]] = []
    with tempfile.TemporaryDirectory(prefix="atomgit-assets-only-") as tmpdir:
        for name in sorted(by_name):
            if name in already:
                print(f"SKIP {name}")
                continue
            try:
                download_github_asset(gh_repo, tag, name, tmpdir, print)
                local_path = os.path.join(tmpdir, name)
                if os.path.getsize(local_path) != by_name[name]:
                    raise RetryableMirrorError("GitHub download size mismatch")
                upload_asset_to_atomgit(token, api_base, encoded_tag, name, local_path, print)
                print(f"UPLOADED {name}")
            except Exception as exc:  # noqa: BLE001 - reported per asset below
                print(f"FAILED {name}: {exc}")
                failures.append((name, exc))

    if failures:
        details = "; ".join(f"{name}: {err}" for name, err in failures)
        if all(isinstance(err, RetryableMirrorError) for _, err in failures):
            raise RetryableMirrorError(details)
        raise SystemExit(f"Failed to mirror asset release {tag}: {details}")

    verify_assets(token, api_base, tag, set(by_name))


if __name__ == "__main__":
    try:
        main()
    except RetryableMirrorError as exc:
        print(f"Transient mirror failure: {exc}", file=sys.stderr)
        sys.exit(TEMPORARY_FAILURE)
    except PermanentMirrorError as exc:
        print(f"Permanent mirror failure: {exc}", file=sys.stderr)
        sys.exit(1)
