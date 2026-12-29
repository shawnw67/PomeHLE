#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import zipfile


def guest_app(path):
    return any(part.lower().endswith((".ipa", ".app"))
               for part in path.replace("\\", "/").split("/"))


FONT_SUFFIXES = (".ttf", ".otf", ".ttc")
INSTRUCTION_LINK_DOCS = (
    "AGENTS.md", "CONTRIBUTING.md", "dev-docs/code-style.md",
    "dev-docs/building.md", "dev-docs/debugging.md",
    "TRANSPORT_DESIGN.md", "LAN_MULTIPLAYER.md", "NETWORK_TRACE.md",
    "MHP2G_LOBBY_TEST.md", "dev-docs/host-fonts.md",
)


def bundled_font(path):
    if path.replace("\\", "/").startswith("tests/TestApp.app/"):
        return False
    return path.lower().endswith(FONT_SUFFIXES)


def check_agent_instructions(root):
    root = Path(root)
    agents = root / "AGENTS.md"
    if not agents.is_file():
        raise ValueError("Missing root AGENTS.md")
    if len(agents.read_bytes()) > 1024:
        raise ValueError("Root AGENTS.md must stay at most 1024 bytes")
    claude = root / "CLAUDE.md"
    if claude.exists():
        text = claude.read_text(encoding="utf-8").strip()
        if len(text) >= 256 or "AGENTS.md" not in text:
            raise ValueError("CLAUDE.md must only be a short pointer to AGENTS.md")
    for rel in INSTRUCTION_LINK_DOCS:
        doc = root / rel
        if not doc.is_file():
            continue
        text = doc.read_text(encoding="utf-8")
        targets = []
        for match in re.finditer(r"\[[^\]]*\]\(([^)]+)\)", text):
            target = match.group(1).split("#", 1)[0].split()[0]
            if target and "://" not in target and not target.startswith("mailto:"):
                targets.append(target)
        for match in re.finditer(r"`([^`\s*<>]+\.(?:md|sh|py))`", text):
            targets.append(match.group(1))
        for target in targets:
            if target.startswith("/"):
                continue
            candidates = (doc.parent / target, root / target,
                          root / "dev-scripts" / target)
            if not any(candidate.exists() for candidate in candidates):
                raise ValueError(f"Broken reference {target!r} in {rel}")


def tracked_files():
    files = subprocess.check_output(["git", "ls-files", "-z"]).decode().split("\0")
    for name in files:
        if not name:
            continue
        relative = name.removeprefix("tests/TestApp.app/")
        if guest_app(relative):
            raise ValueError(f"Unexpected guest app in Git: {name}")
        if bundled_font(name):
            raise ValueError(f"Unexpected bundled font in Git: {name}")


def check_reviews(directory):
    inventory = json.loads((directory / "inventory.json").read_bytes())
    reviews = json.loads((directory / "reviews.json").read_bytes())
    for revision in ("uf", "hyper"):
        if inventory[revision] != reviews[revision]:
            raise ValueError("Review snapshot does not match " + revision)
    files = [item["path"] for item in inventory["files"] + reviews["additional"]]
    if len(files) != len(set(files)):
        raise ValueError("Duplicate inventory path")
    reviewed = set()
    known = set(files)
    for paths in reviews["reviews"].values():
        for path in paths:
            if path not in known or path in reviewed:
                raise ValueError(f"Unknown or multiply reviewed path: {path}")
            reviewed.add(path)


def digest(stream):
    h = hashlib.sha256()
    for block in iter(lambda: stream.read(1024 * 1024), b""):
        h.update(block)
    return h.digest()


def check_contents(apk, native):
    name = "lib/arm64-v8a/libPomeHLE.so"
    with zipfile.ZipFile(apk) as archive:
        names = archive.namelist()
        if any(map(guest_app, names)):
            raise ValueError("APK contains guest application data")
        if any(n.lower().endswith(FONT_SUFFIXES) for n in names):
            raise ValueError("APK bundles a font file")
        if names.count(name) != 1:
            raise ValueError(f"Expected exactly one {name}")
        with archive.open(name) as shipped, native.open("rb") as built:
            if digest(shipped) != digest(built):
                raise ValueError("Packaged library differs from the Rust build")


def signatures(report):
    for version in (1, 2, 3):
        if not re.search(rf"^Verified using v{version} scheme .*: true\s*$", report, re.M):
            raise ValueError(f"Missing APK v{version} signature")


def verify(apk, native, tools):
    check_contents(apk, native)
    # APKs targeting API 28+ may only have v3 checked by default. Include
    # pre-N devices in the verification range to exercise v1 and v2 too.
    signatures(subprocess.check_output(
        [tools / "apksigner", "verify", "--verbose", "--min-sdk-version", "21", apk], text=True))
    subprocess.run([tools / "zipalign", "-c", "-P", "16", "4", apk], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--verify-apk", nargs=3, type=Path,
                        metavar=("APK", "RUST_LIBRARY", "BUILD_TOOLS"))
    args = parser.parse_args()
    if args.verify_apk:
        verify(*args.verify_apk)
    else:
        tracked_files()
        check_agent_instructions(Path("."))
        check_reviews(Path("dev-docs/hyperhle"))
