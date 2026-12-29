#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import tomllib
import unittest
import urllib.parse
import zipfile

import repo_checks as checks

lobby = runpy.run_path(str(Path(__file__).with_name("analyze-mhp2g-lobby-log.py")))


class RepositoryTests(unittest.TestCase):
    def test_app_paths(self):
        for path in ("folder/game.IPA", "payload/Title.App/Info.plist", "x.app"):
            self.assertTrue(checks.guest_app(path))
        self.assertFalse(checks.guest_app("PomeHLE_apps/README.txt"))

    def test_controller_rejects_archives_before_starting(self):
        result = subprocess.run(
            [sys.executable, str(Path(__file__).with_name("controller-smoke-test.py")),
             "--app", "example.ipa"], capture_output=True, text=True)
        self.assertEqual(result.returncode, 2)
        self.assertIn("extracted .app", result.stderr)

    def test_review_snapshot(self):
        with tempfile.TemporaryDirectory() as root:
            folder = Path(root)
            files = dict(uf="a", hyper="b", files=[dict(path="x")])
            (folder / "inventory.json").write_text(json.dumps(files))
            for paths in (["x", "x"], ["y"]):
                data = dict(uf="a", hyper="b", additional=[], reviews={"done": paths})
                (folder / "reviews.json").write_text(json.dumps(data))
                with self.assertRaises(ValueError):
                    checks.check_reviews(folder)

    def test_signatures(self):
        lines = [f"Verified using v{i} scheme (APK Signature Scheme v{i}): true"
                 for i in (1, 2, 3)]
        checks.signatures("\n".join(lines))
        for i in range(3):
            with self.assertRaises(ValueError):
                checks.signatures("\n".join(lines).replace(lines[i], lines[i][:-4] + "false"))

    def test_apk(self):
        with tempfile.TemporaryDirectory() as root:
            native, apk = Path(root, "lib"), Path(root, "test.apk")
            native.write_bytes(b"fresh")
            with zipfile.ZipFile(apk, "w") as archive:
                archive.writestr("lib/arm64-v8a/libPomeHLE.so", b"fresh")
            checks.check_contents(apk, native)
            native.write_bytes(b"stale")
            with self.assertRaises(ValueError):
                checks.check_contents(apk, native)
            native.write_bytes(b"fresh")
            with zipfile.ZipFile(apk, "a") as archive:
                archive.writestr("assets/game.ipa", b"")
            with self.assertRaises(ValueError):
                checks.check_contents(apk, native)
            with zipfile.ZipFile(apk, "w") as archive:
                archive.writestr("lib/arm64-v8a/libPomeHLE.so", b"fresh")
                archive.writestr("assets/bundled.ttf", b"font")
            with self.assertRaises(ValueError):
                checks.check_contents(apk, native)

    def test_font_and_agent_text_rules(self):
        self.assertTrue(checks.bundled_font("assets/Noto.ttf"))
        self.assertTrue(checks.bundled_font("res/font/x.OTF"))
        self.assertFalse(checks.bundled_font("tests/TestApp.app/LiberationMono-Regular.ttf"))
        self.assertFalse(checks.bundled_font("AGENTS.md"))
        checks.check_agent_instructions(Path(__file__).resolve().parent.parent)
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            (root / "AGENTS.md").write_text("See [guide](guide.md).\n")
            (root / "guide.md").write_text("ok\n")
            checks.check_agent_instructions(root)
            (root / "guide.md").unlink()
            with self.assertRaises(ValueError):
                checks.check_agent_instructions(root)
            (root / "guide.md").write_text("ok\n")
            (root / "CLAUDE.md").write_text("Independent conflicting rules\n")
            with self.assertRaises(ValueError):
                checks.check_agent_instructions(root)
            (root / "CLAUDE.md").write_text("See AGENTS.md\n")
            checks.check_agent_instructions(root)
            (root / "AGENTS.md").write_text("x" * 1025)
            with self.assertRaises(ValueError):
                checks.check_agent_instructions(root)

    def test_cmake_policy_env_configured(self):
        root = Path(__file__).resolve().parent.parent
        data = tomllib.loads((root / ".cargo/config.toml").read_text())
        self.assertEqual(data["env"]["CMAKE_POLICY_VERSION_MINIMUM"]["value"], "3.5")

    def test_upload_release_safety(self):
        root = Path(__file__).resolve().parent.parent
        script = root / "dev-scripts/upload-release-draft.sh"
        curl_mock = """#!/usr/bin/env python3
import json, os, sys, urllib.parse
args = sys.argv[1:]
method = 'GET'
url = ''
i = 0
while i < len(args):
    if args[i] == '-X' and i + 1 < len(args):
        method = args[i + 1].upper(); i += 2; continue
    if args[i] in ('-H', '-d', '--data-binary'):
        i += 2; continue
    if args[i].startswith('https://'):
        url = args[i]
    i += 1
with open(os.environ['MOCK_LOG'], 'a') as f:
    f.write(json.dumps({'method': method, 'url': url}) + '\\n')
name = os.environ['MOCK_ASSET']
if method == 'GET' and url.endswith('/releases?per_page=100'):
    print(json.dumps([{'tag_name': 'v1.2.3', 'id': 77, 'draft': json.loads(os.environ['MOCK_DRAFT'])}]))
elif method == 'GET' and url.endswith('/assets'):
    print(json.dumps([{'id': 555, 'name': name}]))
elif method == 'DELETE':
    print('{}')
elif url.startswith('https://uploads.github.com/'):
    q = urllib.parse.parse_qs(urllib.parse.urlparse(url).query)
    print(json.dumps({'name': q.get('name', [''])[0]}))
else:
    print('{}')
"""
        with tempfile.TemporaryDirectory() as td:
            td = Path(td)
            bin_dir = td / "bin"
            bin_dir.mkdir()
            mc = bin_dir / "curl"
            mc.write_text(curl_mock)
            mc.chmod(0o755)
            apk = td / "My Game & Tools #1.apk"
            apk.write_bytes(b"apk-bytes")
            log = td / "curl.log"

            def invoke(repo):
                log.write_text("")
                env = dict(os.environ, PATH=str(bin_dir) + ":" + os.environ["PATH"],
                           GH_TOKEN="offline-token", MOCK_LOG=str(log),
                           GH_REPO=repo, MOCK_DRAFT="true",
                           MOCK_ASSET=apk.name)
                p = subprocess.run([str(script), "v1.2.3", str(apk)],
                                   env=env, capture_output=True, text=True)
                calls = [json.loads(line) for line in log.read_text().splitlines()]
                return p, calls

            for bad_repo in ("touchhle/touchhle", "TOUCHHLE/TOUCHHLE", "a/b/c", "owner"):
                p, calls = invoke(bad_repo)
                self.assertNotEqual(p.returncode, 0)
                self.assertEqual(calls, [])

            p, calls = invoke("shawnw67/PomeHLE")
            self.assertEqual(p.returncode, 0, p.stderr)
            uploads = [c for c in calls if c["method"] == "POST" and "uploads." in c["url"]]
            self.assertEqual(len(uploads), 1)
            parsed = urllib.parse.urlparse(uploads[0]["url"])
            self.assertEqual(urllib.parse.parse_qs(parsed.query).get("name"), [apk.name])
            self.assertEqual(parsed.fragment, "")

            env_draft = dict(os.environ, PATH=str(bin_dir) + ":" + os.environ["PATH"],
                             GH_TOKEN="offline-token", MOCK_LOG=str(log),
                             GH_REPO="shawnw67/PomeHLE", MOCK_DRAFT='"True"',
                             MOCK_ASSET=apk.name)
            log.write_text("")
            p = subprocess.run([str(script), "v1.2.3", str(apk)], env=env_draft,
                               capture_output=True, text=True)
            self.assertNotEqual(p.returncode, 0)
            calls = [json.loads(line) for line in log.read_text().splitlines()]
            self.assertFalse([c for c in calls if c["method"] == "DELETE" or "uploads." in c["url"]])

    def test_pruned_agent_files_stay_pruned(self):
        root = Path(__file__).resolve().parent.parent
        for rel in ("CLAUDE.md", "dev-docs/agent-workflow.md",
                    "dev-docs/hyperhle/INVENTORY.md"):
            self.assertFalse((root / rel).exists(), rel)
        gen = (root / "dev-scripts/hyperhle-inventory.py").read_text()
        self.assertNotIn("INVENTORY.md", gen)
        self.assertLessEqual(len((root / "AGENTS.md").read_bytes()), 1024)

    def test_upload_release_unicode_and_secret_hygiene(self):
        root = Path(__file__).resolve().parent.parent
        script = root / "dev-scripts/upload-release-draft.sh"
        curl_mock = """#!/usr/bin/env python3
import json, os, sys, urllib.parse
args = sys.argv[1:]
method = 'GET'
url = ''
i = 0
while i < len(args):
    if args[i] == '-X' and i + 1 < len(args):
        method = args[i + 1].upper(); i += 2; continue
    if args[i] in ('-H', '-d', '--data-binary'):
        i += 2; continue
    if args[i].startswith('https://'):
        url = args[i]
    i += 1
assert 'offline-secret-token' not in url
with open(os.environ['MOCK_LOG'], 'a') as f:
    f.write(json.dumps({'method': method, 'url': url}) + '\\n')
name = os.environ['MOCK_ASSET']
if method == 'GET' and url.endswith('/releases?per_page=100'):
    print(json.dumps([{'tag_name': 'v1.2.3', 'id': 77, 'draft': True}]))
elif method == 'GET' and url.endswith('/assets'):
    print('[]')
elif url.startswith('https://uploads.github.com/'):
    q = urllib.parse.parse_qs(urllib.parse.urlparse(url).query)
    print(json.dumps({'name': q.get('name', [''])[0]}))
else:
    print('{}')
"""
        with tempfile.TemporaryDirectory() as td:
            td = Path(td)
            bin_dir = td / "bin"
            bin_dir.mkdir()
            mc = bin_dir / "curl"
            mc.write_text(curl_mock)
            mc.chmod(0o755)
            log = td / "curl.log"
            for name in ("My Game & Tools #1.apk", "游戏 安装包#& 版.apk"):
                apk = td / name
                apk.write_bytes(b"apk-bytes")
                log.write_text("")
                env = dict(os.environ, PATH=str(bin_dir) + ":" + os.environ["PATH"],
                           GH_TOKEN="offline-secret-token", MOCK_LOG=str(log),
                           GH_REPO="shawnw67/PomeHLE", MOCK_ASSET=name)
                p = subprocess.run([str(script), "v1.2.3", str(apk)],
                                   env=env, capture_output=True, text=True)
                self.assertEqual(p.returncode, 0, p.stderr)
                self.assertNotIn("offline-secret-token", p.stdout + p.stderr)
                calls = [json.loads(line) for line in log.read_text().splitlines()]
                uploads = [c for c in calls if "uploads." in c["url"]]
                self.assertEqual(len(uploads), 1)
                raw_url = uploads[0]["url"]
                for ch in name:
                    if ord(ch) > 127 or ch in " &#":
                        self.assertNotIn(ch, raw_url)
                parsed = urllib.parse.urlparse(raw_url)
                self.assertEqual(parsed.fragment, "")
                self.assertEqual(
                    urllib.parse.parse_qs(parsed.query)["name"], [name])
                self.assertIn(urllib.parse.quote(name, safe=""), raw_url)

    def test_lobby(self):
        lobby["self_test"]()

    def test_bad_records_are_atomic(self):
        def record(event, **details):
            return dict(event=event, details=details)
        match = "[GameCenterSupport setMyMatch:]"
        auth = "[GKLocalPlayer isAuthenticated]"
        bad = [None, [], {}, record(1), record("api_invoked", api=match),
               record("api_returned", api=auth), record("gamekit_transport", delivery=[]),
               record("api_invoked", api=None), dict(event="trace_truncated", details=[])]
        for value in (None, [], [1], {}, "12", [0, True], [-1, 0], [2**32, 0], [0, 2.0]):
            bad.append(record("api_returned", api=auth, return_r0_r1=value))
            bad.append(record("api_invoked", api=match, args_r0_r3=value))
        valid = [record("api_invoked", api="dispatch Block invocation", args_r0_r3=None),
                 record("extension", future=[]), record("trace_truncated")]
        result = lobby["analyze"]("[NetworkTrace] " + json.dumps(r) for r in valid + bad)
        self.assertEqual(result["malformed_records"], len(bad))
        self.assertTrue(result["truncated"])
        self.assertFalse(result["authenticated_observed"])
        self.assertFalse(result["game_installed_non_nil_match_observed"])
        self.assertEqual(result["last_observed_api"]["api"], "dispatch Block invocation")


if __name__ == "__main__":
    unittest.main()
