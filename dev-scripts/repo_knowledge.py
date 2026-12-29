#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Indexed on-demand retrieval over non-auto-loaded repo Markdown knowledge.

Agents should query only the evidence/design sections relevant to a task instead
of loading multi-hundred-KB logs into the prompt. Retrieval results are historical
records, not authoritative agent rules; verify behavior against current code.
"""
import argparse
import collections
import dataclasses
import gzip
import hashlib
import json
import math
import os
from pathlib import Path
import re
import subprocess
import tempfile

CACHE_FORMAT_VERSION = 2
MAX_CHUNK_BYTES = 3000
MIN_MAX_BYTES = 400
DEFAULT_LIMIT = 6
DEFAULT_MAX_BYTES = 6000
HEADING_WEIGHT = 2.0

# Only non-auto-loaded reference Markdown is indexed; rule files are excluded.
DEFAULT_EXCLUDE_FILES = frozenset({"AGENTS.md", "CLAUDE.md", "dev-docs/hyperhle/INVENTORY.md"})
DEFAULT_EXCLUDE_PREFIXES = ("test-builds/", "vendor/", "promo-video/")


def default_sources(root):
    """All non-rule Markdown reference docs (tracked plus new untracked files).

    Excludes auto-loaded instruction files (already in agent context), generated
    mirrors, test artifacts, and vendored/marketing docs. Adding a new Markdown
    doc to the repo makes it searchable automatically without editing an allowlist.
    """
    root = Path(root)
    names = None
    try:
        out = subprocess.check_output(
            ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "*.md"],
            cwd=root, timeout=15, stderr=subprocess.DEVNULL,
        )
        names = sorted(set(n for n in out.decode("utf-8").split("\0") if n))
    except (OSError, subprocess.SubprocessError, UnicodeDecodeError):
        names = sorted(str(p.relative_to(root)) for p in root.rglob("*.md"))
    return tuple(
        rel for rel in names
        if rel not in DEFAULT_EXCLUDE_FILES
        and not rel.startswith(DEFAULT_EXCLUDE_PREFIXES)
        and (root / rel).is_file()
    )


ASCII_TERM_RE = re.compile(r"[a-z0-9_]+(?:[_.:/=\-][a-z0-9_]+)*")
CJK_RUN_RE = re.compile(r"[\u3400-\u9fff]+")
ATX_HEADING_RE = re.compile(r"^(#{1,6})[ \t]+(.+?)[ \t]*#*[ \t]*$")
FENCE_RE = re.compile(r"^(`{3,}|~{3,})")


@dataclasses.dataclass(frozen=True)
class Chunk:
    path: str
    start_line: int
    end_line: int
    part: int
    heading: str
    text: str

    @property
    def key(self):
        return f"{self.path}:{self.start_line}-{self.end_line}:{self.part}"


def tokenize(text):
    """Language-agnostic tokens: ASCII identifiers/subtokens + CJK unigrams/bigrams."""
    lower = text.lower()
    tokens = []
    for m in ASCII_TERM_RE.finditer(lower):
        full = m.group(0)
        tokens.append(full)
        if "=" in full:
            left = full.split("=", 1)[0]
            if len(left) > 1:
                tokens.append(left)
        if re.search(r"[_.:/=\-]", full):
            tokens.extend(t for t in re.split(r"[_.:/=\-]+", full) if len(t) > 1)
    for m in CJK_RUN_RE.finditer(text):
        run = m.group(0)
        if len(run) == 1:
            tokens.append(run)
        else:
            # Bigrams (plus isolated single-char queries) carry CJK word signal
            # without single-char noise from unrelated multi-char words.
            tokens.extend(run[i:i + 2] for i in range(len(run) - 1))
    return tokens


def exact_terms(query):
    """Distinctive literal terms worth a substring-match boost."""
    terms = set()
    for q in re.findall(r'"([^"]+)"', query):
        q = q.strip().lower()
        if len(q) >= 3:
            terms.add(q)
    cleaned = re.sub(r'"[^"]+"', " ", query.lower())
    for tok in re.split(r"\s+", cleaned):
        tok = tok.strip("`'\"()[]{},;<>")
        is_ascii_id = bool(ASCII_TERM_RE.fullmatch(tok)) and len(tok) >= 3
        is_cjk_word = bool(CJK_RUN_RE.search(tok)) and len(tok) >= 2
        if is_ascii_id or is_cjk_word:
            terms.add(tok)
    return sorted(terms)


def chunk_markdown(rel_path, text, max_chunk_bytes=MAX_CHUNK_BYTES):
    """Split on ATX headings outside code fences; split oversized sections on lines."""
    if max_chunk_bytes < 500:
        raise ValueError("max_chunk_bytes must be >= 500")
    lines = text.splitlines()
    chunks = []
    stack = []  # list of (level, title)
    buf = []  # list of (1-based line_no, line_text)
    part = 0

    def current_breadcrumb():
        return " › ".join(title for _, title in stack)

    def flush():
        nonlocal buf, part
        if not buf:
            return
        # Avoid emitting whitespace-only chunks.
        if not any(line.strip() for _, line in buf):
            buf = []
            return
        chunks.append(Chunk(
            path=rel_path,
            start_line=buf[0][0],
            end_line=buf[-1][0],
            part=part,
            heading=current_breadcrumb(),
            text="\n".join(line for _, line in buf),
        ))
        part += 1
        buf = []

    fence_marker = None
    for idx, line in enumerate(lines, start=1):
        fm = FENCE_RE.match(line.strip())
        if fm:
            marker = fm.group(1)
            if fence_marker is None:
                fence_marker = marker
            elif marker[0] == fence_marker[0] and len(marker) >= len(fence_marker):
                fence_marker = None
        hm = None if fence_marker else ATX_HEADING_RE.match(line)
        if hm:
            flush()
            part = 0
            level = len(hm.group(1))
            title = hm.group(2).strip()
            stack = [(lv, t) for lv, t in stack if lv < level]
            stack.append((level, title))
        line_bytes = len(line.encode("utf-8")) + 1
        buf_bytes = sum(len(l.encode("utf-8")) + 1 for _, l in buf)
        if buf and buf_bytes + line_bytes > max_chunk_bytes:
            flush()
        buf.append((idx, line))
    flush()
    return chunks


def _chunk_tfs(chunk):
    body_tf = collections.Counter(tokenize(chunk.text))
    head_tf = collections.Counter(tokenize(chunk.heading))
    merged = dict(body_tf)
    for tok, count in head_tf.items():
        merged[tok] = merged.get(tok, 0.0) + HEADING_WEIGHT * count
    return merged


class KnowledgeIndex:
    """BM25 inverted index with exact-identifier boosting and incremental cache."""

    def __init__(self, chunks, sources_meta=None, precomputed=None):
        self.chunks = list(chunks)
        self.sources_meta = dict(sources_meta or {})
        self.postings = collections.defaultdict(list)
        self.lengths = []
        if precomputed is not None:
            self.postings.update(precomputed["postings"])
            self.lengths = precomputed["lengths"]
        else:
            for i, chunk in enumerate(self.chunks):
                tfs = _chunk_tfs(chunk)
                self.lengths.append(sum(tfs.values()))
                for tok, tf in tfs.items():
                    self.postings[tok].append((i, tf))
        self.texts_lower = [chunk.text.lower() for chunk in self.chunks]
        self.headings_lower = [chunk.heading.lower() for chunk in self.chunks]
        self.avgdl = (sum(self.lengths) / len(self.lengths)) if self.chunks else 1.0
        self.n_docs = max(1, len(self.chunks))

    def _idf(self, token):
        df = len(self.postings.get(token, ()))
        return math.log(1.0 + (self.n_docs - df + 0.5) / (df + 0.5))

    def rank(self, query, limit=DEFAULT_LIMIT, path_filter=None):
        if not query or not query.strip():
            raise ValueError("query must be non-empty")
        if limit < 1:
            raise ValueError("limit must be >= 1")
        scores = collections.defaultdict(float)
        q_idf = {tok: self._idf(tok) for tok in set(tokenize(query))}
        k1, b = 1.5, 0.75
        for tok, idf in q_idf.items():
            # CJK bigrams are noisier than explicit ASCII identifiers; downweight
            # them so a cloud of generic words cannot drown a specific symbol.
            weight = 0.6 if (CJK_RUN_RE.search(tok) and tok.isascii() is False and "=" not in tok and len(tok) <= 3) else 1.0
            for i, tf in self.postings.get(tok, ()):
                dl = max(1, self.lengths[i])
                scores[i] += weight * idf * (tf * (k1 + 1.0)) / (tf + k1 * (1.0 - b + b * dl / self.avgdl))
        for term in exact_terms(query):
            # IDF-scaled exact bonus: rare selectors/env vars/acronyms matter more.
            exact_idf = self._idf(term)
            body_bonus = min(max(exact_idf, 1.0), 10.0) * 1.2
            head_bonus = min(max(exact_idf, 1.0), 10.0) * 1.8
            for i in range(len(self.chunks)):
                if term in self.texts_lower[i]:
                    scores[i] += body_bonus
                if term in self.headings_lower[i]:
                    scores[i] += head_bonus
        pf = path_filter.lower() if path_filter else None
        ranked = []
        for i, sc in scores.items():
            if sc <= 0:
                continue
            if pf and pf not in self.chunks[i].path.lower():
                continue
            ranked.append((sc, i))
        ranked.sort(key=lambda item: (-item[0], self.chunks[item[1]].start_line, self.chunks[item[1]].path))
        # Greedy source diversity: prevent one verbose file's adjacent sections from
        # filling all top-k slots and hiding a better-matching answer elsewhere.
        pool = ranked[:max(limit * 8, 40)]
        chosen = []
        file_counts = collections.Counter()
        while pool and len(chosen) < limit:
            best_pos = max(range(len(pool)), key=lambda p: pool[p][0] * (0.45 ** file_counts[self.chunks[pool[p][1]].path]))
            sc, i = pool.pop(best_pos)
            file_counts[self.chunks[i].path] += 1
            chosen.append((sc, i))
        hits = []
        for sc, i in chosen:
            c = self.chunks[i]
            snippet, sn_start, sn_end = self._snippet(c, q_idf, exact_terms(query))
            hits.append({
                "score": round(sc, 4),
                "path": c.path,
                "start_line": sn_start,
                "end_line": sn_end,
                "chunk_start_line": c.start_line,
                "chunk_end_line": c.end_line,
                "heading": c.heading,
                "snippet": snippet,
            })
        return hits

    @staticmethod
    def _snippet(chunk, q_idf, terms, window_bytes=2200):
        lines = chunk.text.split("\n")
        line_scores = []
        for line in lines:
            low = line.lower()
            s = sum(min(idf, 5.0) for tok, idf in q_idf.items() if len(tok) >= 2 and tok in low)
            s += sum(12.0 for term in terms if term in low)
            line_scores.append(s)
        anchor = max(range(len(lines)), key=lambda i: line_scores[i]) if max(line_scores) > 0 else 0

        # Choose the highest-relevance contiguous line window within byte budget.
        best = None
        max_start = min(len(lines), anchor + 2)
        min_start = max(0, anchor - 8)
        for start in range(min_start, max_start):
            size = 0
            score_sum = 0.0
            for end in range(start, len(lines)):
                line_bytes = len(lines[end].encode("utf-8")) + 1
                if size + line_bytes > window_bytes and end > start:
                    break
                size += line_bytes
                score_sum += line_scores[end]
                if end < start:
                    continue
                # Prefer higher summed relevance, then fuller surrounding context.
                cand = (round(score_sum, 3), size, -(end - start), -start, start, end)
                if best is None or cand > best:
                    best = cand
        start, end = best[4], best[5]
        window_lines = lines[start:end + 1]
        text = "\n".join(window_lines)
        if len(text.encode("utf-8")) > window_bytes:
            text = text.encode("utf-8")[:window_bytes].decode("utf-8", errors="ignore")
        return text, chunk.start_line + start, chunk.start_line + end

    def to_dict(self):
        return {
            "version": CACHE_FORMAT_VERSION,
            "sources_meta": self.sources_meta,
            "chunks": [dataclasses.asdict(c) for c in self.chunks],
            "postings": {k: v for k, v in self.postings.items()},
            "lengths": self.lengths,
        }

    @classmethod
    def from_dict(cls, data):
        if data.get("version") != CACHE_FORMAT_VERSION:
            raise ValueError("Unsupported knowledge index cache version")
        chunks = [Chunk(**row) for row in data["chunks"]]
        pre = {"postings": data["postings"], "lengths": data["lengths"]}
        return cls(chunks, data.get("sources_meta", {}), precomputed=pre)


def _read_sources(root, sources):
    texts, meta = {}, {}
    for rel in sources:
        p = root / rel
        if not p.is_file():
            continue
        raw = p.read_bytes()
        rel_posix = Path(rel).as_posix()
        texts[rel_posix] = raw.decode("utf-8", errors="replace")
        meta[rel_posix] = hashlib.sha256(raw).hexdigest()
    return texts, meta


def default_cache_path(root):
    git_path = root / ".git"
    if git_path.is_dir():
        return git_path / f"pomehle-knowledge-index-v{CACHE_FORMAT_VERSION}.json.gz"
    return None


def _load_cache(cache_path):
    try:
        with gzip.open(cache_path, "rb") as fh:
            raw = fh.read()
        return json.loads(raw.decode("utf-8"))
    except (OSError, EOFError, ValueError, UnicodeDecodeError, gzip.BadGzipFile):
        return None


def _save_cache(cache_path, index):
    try:
        payload = json.dumps(index.to_dict(), ensure_ascii=False, separators=(",", ":")).encode("utf-8")
        fd, tmp = tempfile.mkstemp(dir=str(cache_path.parent), prefix=".kidx-", suffix=".tmp")
        try:
            with os.fdopen(fd, "wb") as fh:
                fh.write(gzip.compress(payload, compresslevel=3, mtime=0))
            os.replace(tmp, cache_path)
        finally:
            if os.path.exists(tmp):
                os.unlink(tmp)
    except OSError:
        pass  # Read-only git dir: index still works in memory.


def get_index(root, sources=None, use_cache=True, rebuild=False):
    root = Path(root).resolve()
    sources = default_sources(root) if sources is None else tuple(sources)
    _, current_meta = _read_sources(root, sources)
    cache_path = default_cache_path(root) if use_cache else None
    if use_cache and cache_path and cache_path.is_file() and not rebuild:
        cached = _load_cache(cache_path)
        if cached is not None and cached.get("sources_meta") == current_meta:
            try:
                return KnowledgeIndex.from_dict(cached)
            except (KeyError, TypeError, ValueError):
                pass
    texts, meta = _read_sources(root, sources)
    chunks = []
    for rel, text in texts.items():
        chunks.extend(chunk_markdown(rel, text))
    index = KnowledgeIndex(chunks, meta)
    if use_cache and cache_path:
        _save_cache(cache_path, index)
    return index


def render_text(query, hits, max_bytes=DEFAULT_MAX_BYTES):
    if max_bytes < MIN_MAX_BYTES:
        raise ValueError(f"max_bytes must be >= {MIN_MAX_BYTES}")
    header = (
        f"Query: {query}\n"
        "Note: snippets are historical/reference evidence; verify against current code. "
        "Exact line ranges match source files.\n"
    )
    out = header
    shown = 0
    for h in hits:
        crumb = f" ({h['heading']})" if h["heading"] else ""
        block = (
            f"\n--- {h['path']}:{h['start_line']}-{h['end_line']} "
            f"[score={h['score']}]{crumb}\n"
            f"{h['snippet']}\n"
        )
        if len((out + block).encode("utf-8")) > max_bytes:
            # If nothing fit yet, try a compact 4-line window from this hit's snippet.
            if shown == 0:
                short_lines = h["snippet"].split("\n")[:4]
                short_text = "\n".join(short_lines)
                compact = (
                    f"\n--- {h['path']}:{h['start_line']}-{h['start_line'] + len(short_lines) - 1} "
                    f"[score={h['score']}]\n{short_text}\n"
                )
                if len((out + compact).encode("utf-8")) <= max_bytes:
                    out += compact
                    shown += 1
            break
        out += block
        shown += 1
    if len(out.encode("utf-8")) > max_bytes:
        out = out.encode("utf-8")[:max_bytes - 20].decode("utf-8", errors="ignore") + "\n…(truncated)\n"
    return out


def render_json(query, hits, max_bytes=DEFAULT_MAX_BYTES):
    if max_bytes < MIN_MAX_BYTES:
        raise ValueError(f"max_bytes must be >= {MIN_MAX_BYTES}")
    selected = []
    for h in hits:
        candidate = {
            "query": query,
            "note": "Historical/reference evidence, not authoritative rules; verify against code.",
            "results": selected + [h],
        }
        blob = json.dumps(candidate, ensure_ascii=False, indent=2) + "\n"
        if len(blob.encode("utf-8")) > max_bytes and selected:
            break
        if len(blob.encode("utf-8")) > max_bytes:
            # Compact snippet lines for the first result if budget is tight.
            lines = h["snippet"].split("\n")[:3]
            compact_h = dict(h, snippet="\n".join(lines),
                             end_line=h["start_line"] + len(lines) - 1)
            candidate["results"] = [compact_h]
            blob = json.dumps(candidate, ensure_ascii=False, indent=2) + "\n"
            if len(blob.encode("utf-8")) <= max_bytes:
                selected.append(compact_h)
            break
        selected.append(h)
    final = {
        "query": query,
        "note": "Historical/reference evidence, not authoritative rules; verify against code.",
        "results": selected,
    }
    blob = json.dumps(final, ensure_ascii=False, indent=2) + "\n"
    return blob


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Query indexed repo history/design Markdown with a strict byte budget.")
    sub = parser.add_subparsers(dest="command", required=True)
    p_q = sub.add_parser("query", help="Search knowledge sections and print budgeted snippets")
    p_q.add_argument("terms", help="Query terms (identifiers, selectors, hex addresses or CJK text)")
    p_q.add_argument("--limit", type=int, default=DEFAULT_LIMIT, help="Max ranked candidates (default 6)")
    p_q.add_argument("--max-bytes", type=int, default=DEFAULT_MAX_BYTES,
                    help=f"Hard output byte budget, >= {MIN_MAX_BYTES} (default {DEFAULT_MAX_BYTES})")
    p_q.add_argument("--path", default=None, help="Case-insensitive source path substring filter")
    p_q.add_argument("--json", action="store_true", help="Emit JSON instead of plain text")
    p_q.add_argument("--rebuild", action="store_true", help="Force full index rebuild")

    p_b = sub.add_parser("build", help="Build/update the incremental index cache in .git/")
    p_b.add_argument("--rebuild", action="store_true", help="Force full rebuild even if hashes match")

    args = parser.parse_args(argv)
    root = Path(__file__).resolve().parent.parent
    if args.command == "build":
        idx = get_index(root, rebuild=args.rebuild)
        files = len({c.path for c in idx.chunks})
        print(f"Indexed {len(idx.chunks)} chunks across {files} files "
              f"(avgdl={idx.avgdl:.1f} tokens).")
        return 0

    if args.limit < 1:
        parser.error("--limit must be >= 1")
    if args.max_bytes < MIN_MAX_BYTES:
        parser.error(f"--max-bytes must be >= {MIN_MAX_BYTES}")
    idx = get_index(root, rebuild=args.rebuild)
    hits = idx.rank(args.terms, limit=args.limit, path_filter=args.path)
    if args.json:
        sys_out = render_json(args.terms, hits, args.max_bytes)
    else:
        sys_out = render_text(args.terms, hits, args.max_bytes)
    print(sys_out, end="")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
