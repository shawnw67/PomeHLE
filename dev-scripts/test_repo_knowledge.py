#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

import repo_knowledge as rk

REPO_ROOT = Path(__file__).resolve().parent.parent
SCRIPT = REPO_ROOT / "dev-scripts" / "repo_knowledge.py"


class KnowledgeIndexTests(unittest.TestCase):
    def test_tokenize_mixed_cjk_and_identifiers(self):
        toks = rk.tokenize("使用 POMEHLE_ARM64_METAL_BACKEND=vulkan 渲染，isValidBuildLocation: 返回 0x1000ed988")
        self.assertIn("pomehle_arm64_metal_backend=vulkan", toks)
        self.assertIn("pomehle", toks)
        self.assertIn("metal", toks)
        self.assertIn("backend", toks)
        self.assertIn("isvalidbuildlocation", toks)
        self.assertIn("0x1000ed988", toks)
        self.assertIn("渲染", toks)
        self.assertNotIn("渲", toks)
        self.assertIn("渲", rk.tokenize("渲"))

    def test_chunker_respects_fences_breadcrumbs_and_lines(self):
        text = (
            "# Top\n"
            "intro line\n"
            "```bash\n"
            "# not a heading\n"
            "## also not a heading\n"
            "```\n"
            "## Sec A\n"
            "body A\n"
            "### Sub B\n"
            "body B\n"
        )
        chunks = rk.chunk_markdown("docs/sample.md", text)
        full = "\n".join(c.text for c in chunks)
        self.assertIn("# not a heading", full)
        # Reassemble original lines by exact positions.
        lines = text.splitlines()
        for c in chunks:
            self.assertEqual(c.text.split("\n"),
                             lines[c.start_line - 1:c.end_line])
        headings = [c.heading for c in chunks]
        self.assertTrue(any("Top › Sec A › Sub B" in h for h in headings), headings)
        # No chunk splits a fenced heading into a fake breadcrumb.
        self.assertFalse(any("not a heading" in h for h in headings))

    def test_chunker_splits_oversized_sections_with_exact_lines(self):
        body = "\n".join(f"第 {i} 行 " + "纹理测试" * 10 for i in range(1, 401))
        text = "# 大块\n" + body + "\n"
        chunks = rk.chunk_markdown("docs/big.md", text, max_chunk_bytes=1500)
        self.assertGreater(len(chunks), 3)
        lines = text.splitlines()
        covered = []
        for c in chunks:
            seg = lines[c.start_line - 1:c.end_line]
            self.assertEqual(c.text.split("\n"), seg)
            self.assertTrue(c.heading.startswith("大块"))
            self.assertLessEqual(len(c.text.encode("utf-8")), 1500)
            covered.extend(range(c.start_line, c.end_line + 1))
        self.assertEqual(covered, list(range(1, len(lines) + 1)))

    def test_ranking_exact_symbol_boost_and_path_filter(self):
        c1 = rk.chunk_markdown("dev-docs/arm64.md", "# Metal\nuse Vulkan backend now\n" + ("generic filler words\n" * 50))[0]
        c2 = rk.chunk_markdown("dev-docs/other.md", "# Other\nmetal metal metal words filler\n")[0]
        c3 = rk.chunk_markdown("dev-docs/arm64.md", "# Vulkan Env\nPOMEHLE_ARM64_METAL_BACKEND=vulkan switches backend\n")[0]
        idx = rk.KnowledgeIndex([c1, c2, c3])
        hits = idx.rank("POMEHLE_ARM64_METAL_BACKEND", limit=2)
        self.assertTrue(hits)
        self.assertEqual(hits[0]["path"], "dev-docs/arm64.md")
        self.assertIn("POMEHLE_ARM64_METAL_BACKEND", hits[0]["snippet"])
        only_other = idx.rank("vulkan", limit=5, path_filter="other.md")
        self.assertTrue(all(h["path"] == "dev-docs/other.md" for h in only_other))
        with self.assertRaises(ValueError):
            idx.rank("   ")
        with self.assertRaises(ValueError):
            idx.rank("vulkan", limit=0)

    def test_budget_and_verbatim_line_ranges(self):
        body = "\n".join(f"第 {i} 行 关于纹理与渲染的详细记录文字描述内容。" for i in range(1, 200))
        chunks = rk.chunk_markdown("dev-docs/arm64.md", "# 纹理日志\n" + body + "\n")
        idx = rk.KnowledgeIndex(chunks)
        for budget in (400, 600, 1500, 5000):
            hits = idx.rank("纹理 渲染", limit=8)
            txt = rk.render_text("纹理 渲染", hits, budget)
            js = rk.render_json("纹理 渲染", hits, budget)
            self.assertLessEqual(len(txt.encode("utf-8")), budget, budget)
            self.assertLessEqual(len(js.encode("utf-8")), budget, budget)
            parsed = json.loads(js)
            lines = body.split("\n")
            for h in parsed["results"]:
                # Source text includes heading line 1; adjust source slice.
                all_lines = ("# 纹理日志\n" + body).split("\n")
                seg = "\n".join(all_lines[h["start_line"] - 1:h["end_line"]])
                self.assertTrue(h["snippet"] in seg or seg.startswith(h["snippet"][:40]), h)
                self.assertLessEqual(h["start_line"], h["end_line"])
        with self.assertRaises(ValueError):
            rk.render_text("q", [], 100)

    def test_incremental_cache_invalidation_and_corruption_recovery(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / ".git").mkdir()
            (root / "docs").mkdir()
            doc1 = root / "docs" / "a.md"
            doc1.write_text("# Alpha\nalpha alpha initial content\n")
            sources = ("docs/a.md", "docs/missing.md")
            idx1 = rk.get_index(root, sources=sources)
            cache = rk.default_cache_path(root)
            self.assertIsNotNone(cache)
            self.assertTrue(cache.is_file())
            mtime1 = cache.stat().st_mtime_ns
            time.sleep(0.01)
            # Unchanged hashes: cache file must not be rewritten, results identical.
            idx2 = rk.get_index(root, sources=sources)
            self.assertEqual(cache.stat().st_mtime_ns, mtime1)
            self.assertEqual(len(idx1.chunks), len(idx2.chunks))
            # Modify source: cache invalidates and new content appears.
            doc1.write_text("# Beta\nbravo_unique_token fresh content\n")
            idx3 = rk.get_index(root, sources=sources)
            hits = idx3.rank("bravo_unique_token", limit=2)
            self.assertTrue(hits)
            self.assertIn("bravo_unique_token", hits[0]["snippet"])
            # Corrupt gzip cache: get_index recovers cleanly by rebuilding.
            cache.write_bytes(b"not-a-valid-gzip-stream")
            idx4 = rk.get_index(root, sources=sources)
            self.assertTrue(idx4.rank("bravo_unique_token"))
            # Non-directory .git (worktree gitfile): cache disabled, still works.
            import shutil
            shutil.rmtree(root / ".git")
            (root / ".git").write_text("gitdir: /elsewhere\n")
            self.assertIsNone(rk.default_cache_path(root))
            self.assertTrue(rk.get_index(root, sources=sources).rank("bravo_unique_token"))

    def test_real_corpus_exclusions_and_representative_queries(self):
        sources = set(rk.default_sources(REPO_ROOT))
        self.assertNotIn("AGENTS.md", sources)
        self.assertNotIn("CLAUDE.md", sources)
        self.assertIn("dev-docs/arm64.md", sources)
        self.assertIn("dev-docs/game-compatibility.md", sources)
        self.assertFalse(any(s.startswith("vendor/") or "INVENTORY.md" in s or s.startswith("test-builds/") for s in sources))
        # New Markdown docs under any repo folder are discovered without allowlist edits.
        with tempfile.TemporaryDirectory() as td:
            fake = Path(td)
            (fake / "custom-sub").mkdir()
            (fake / "custom-sub" / "brand-new.md").write_text("# New\nfresh_doc_symbol_123\n")
            self.assertIn("custom-sub/brand-new.md", rk.default_sources(fake))
        idx = rk.get_index(REPO_ROOT)
        self.assertGreater(len(idx.chunks), 400)
        # All indexed paths are from the discovered source set.
        for c in idx.chunks:
            self.assertIn(c.path, sources)
        cases = [
            ("isValidBuildLocation", "dev-docs/arm64.md"),
            ("POMEHLE_ARM64_METAL_BACKEND", "dev-docs/arm64.md"),
            ("scheduler-locking", "dev-docs/debugging.md"),
            ("AHardwareBuffer", "dev-docs/arm64.md"),
            ("fileSystemAttributesAtPath", "dev-docs/game-compatibility.md"),
        ]
        for q, expected_path in cases:
            hits = idx.rank(q, limit=5)
            paths = [h["path"] for h in hits]
            self.assertIn(expected_path, paths, f"{q}: {paths}")
            for h in hits[:2]:
                raw_lines = (REPO_ROOT / h["path"]).read_text(encoding="utf-8").splitlines()
                src_slice = "\n".join(raw_lines[h["start_line"] - 1:h["end_line"]])
                self.assertTrue(
                    h["snippet"] == src_slice or (h["start_line"] == h["end_line"] and src_slice.startswith(h["snippet"])),
                    f"snippet/line mismatch for {h['path']}:{h['start_line']}-{h['end_line']}")

    def test_cli_end_to_end_json_text_and_validation(self):
        py = sys.executable
        h = subprocess.run([py, "-B", str(SCRIPT), "--help"], capture_output=True, text=True)
        self.assertEqual(h.returncode, 0)
        self.assertIn("query", h.stdout)
        rj = subprocess.run(
            [py, "-B", str(SCRIPT), "query", "isValidBuildLocation", "--json",
             "--limit", "3", "--max-bytes", "3000"],
            capture_output=True, text=True)
        self.assertEqual(rj.returncode, 0, rj.stderr)
        self.assertLessEqual(len(rj.stdout.encode("utf-8")), 3000)
        data = json.loads(rj.stdout)
        self.assertEqual(data["query"], "isValidBuildLocation")
        self.assertTrue(data["results"])
        for bad_args in (
            ["query", "x", "--max-bytes", "50"],
            ["query", "x", "--limit", "0"],
        ):
            rb = subprocess.run([py, "-B", str(SCRIPT), *bad_args],
                                capture_output=True, text=True)
            self.assertNotEqual(rb.returncode, 0)

    def test_cache_version_mismatch_and_source_diversity(self):
        with self.assertRaises(ValueError):
            rk.KnowledgeIndex.from_dict({"version": 999, "chunks": []})
        # Many sections in one verbose file must not monopolize every top result.
        verbose = "# A\n" + "\n".join(f"## Sec {i}\nzebraquark metal vulkan detail {i}\n" for i in range(8))
        other = "# B\nother note\nzebraquark once\n"
        chunks = rk.chunk_markdown("a.md", verbose) + rk.chunk_markdown("b.md", other)
        idx = rk.KnowledgeIndex(chunks)
        top3_paths = [h["path"] for h in idx.rank("zebraquark metal", limit=3)]
        self.assertIn("b.md", top3_paths)


if __name__ == "__main__":
    unittest.main()
