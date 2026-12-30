"""Synthetic parser fixtures only. Actual comparisons require device logs."""
import contextlib
import io
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from compare import (
    THREAD_COUNTS, SCOPE_COUNTS, ES3_COUNTS, ES2_COUNTS, LEGACY_COUNTS, PASS_CASES, PREVIOUS_COUNTS, SAMPLE_COUNTS,
    BINARY_SUPPORT, BINARY_RESTORE, compare_runtime, feedback_layout, main, runtime_trace, trace,
)


class TestTrace(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.log = Path(work.name) / "test.log"
        self.names = [f"test_{n}" for n in range(46)] + sorted(PASS_CASES)

    def write(self, names, source="ios-device", count=49, complete=1):
        rows = [f"TRACE_METAL case={key} value=5 expected=9" for key in names]
        self.log.write_text(f"TRACE_METAL_SOURCE platform={source}\n" + "\n".join(rows)
                            + f"\nTRACE_METAL_END completed={complete} cases={count}\n")

    def test_preserves_values_independently_of_expectations(self):
        self.write(self.names)
        self.assertEqual(trace(self.log, ios=True)["pass_load"], (5, 9))

    def test_requires_device_and_complete_record(self):
        for opts in (dict(source="ios-simulator"), dict(count=46), dict(complete=0)):
            with self.subTest(opts=opts), self.assertRaises(ValueError):
                self.write(self.names, **opts)
                trace(self.log, ios=True)

    def test_incomplete_and_duplicate_rows(self):
        for names in (self.names[:-1], self.names[1:], self.names + ["test_1"]):
            with self.subTest(size=len(names)), self.assertRaises(ValueError):
                self.write(names)
                trace(self.log)

    def test_legacy_baseline_only_when_allowed(self):
        self.write(self.names[:46], count=46)
        self.assertEqual(len(trace(self.log)), 46)
        with self.assertRaises(ValueError):
            trace(self.log, require_current=True)

    def test_runtime_requires_complete_matching_device_record(self):
        ref = Path(__file__).with_name("ios-27.3-a20-pro.txt")
        values = runtime_trace(ref, ios=True)
        lines = ref.read_text().splitlines()
        row = next(line for line in lines if "TRACE_IOS " in line)
        self.log.write_text(ref.read_text().replace(row, row.replace("case=", "case=other_")))
        with self.assertRaises(ValueError):
            compare_runtime(self.log, values)
        for invalid in (lines + [row], [line for line in lines if line != row],
                        lines[1:], lines[:-1], lines + ["test result: FAILED."],
                        lines + ["TRACE_IOS corrupted"]):
            self.log.write_text("\n".join(invalid))
            with self.assertRaises(ValueError):
                runtime_trace(self.log, ios=True)

    def test_runtime_uses_actual_values_and_reports_drift(self):
        ref = Path(__file__).with_name("ios-27.3-a20-pro.txt")
        values = runtime_trace(ref, ios=True)
        sample = "TRACE_IOS family=gles case=es1_invalid_string value=1,0,0,0,1280"
        self.assertIn(sample, ref.read_text())
        self.log.write_text(ref.read_text().replace(sample, sample.replace("1280", "0")))
        with contextlib.redirect_stdout(io.StringIO()) as report:
            self.assertFalse(compare_runtime(ref, values))
            self.assertTrue(compare_runtime(self.log, values))
        self.assertIn(f"gles 1/{SAMPLE_COUNTS['gles']} mismatches", report.getvalue())

    def test_feedback_spec_is_explicit_and_preserves_raw_report(self):
        ref = Path(__file__).with_name("ios-27.3-a20-pro.txt")
        args = [str(self.log), "--ios", str(ref)]
        for flags in ([], ["--runtime"], ["--require-current"]):
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                main(args + flags + ["--feedback-spec"])
        args += ["--runtime", "--require-current"]
        expected = feedback_layout()
        self.assertEqual(len(expected), 25)
        self.assertEqual(expected["gles", "es3_feedback_second"], "20,39,74,255,0")
        self.assertEqual(expected["gles", "es3_feedback_matrix_single3_data"],
                         f"{0xff4a2714},{0xff4d2915},0,0,0")
        self.assertEqual(expected["gles", "es3_feedback_matrix_gap03_zero_meta"], "2,3,1,1,0")
        rows = runtime_trace(ref, ios=True)
        rows.update(expected)
        self.log.write_text("\n".join(f"TRACE_IOS family={f} case={k} value={v}"
                                      for (f, k), v in rows.items()))
        with contextlib.redirect_stdout(io.StringIO()) as raw:
            self.assertEqual(main(args), 1)
        with contextlib.redirect_stdout(io.StringIO()) as gated:
            self.assertEqual(main(args + ["--feedback-spec"]), 0)
        self.assertIn("gles/es3_feedback_second:", raw.getvalue())
        self.assertTrue(gated.getvalue().startswith(raw.getvalue()))
        self.assertIn("GLES 3.0 spec 0/25 violations", gated.getvalue())

    def test_feedback_spec_rejects_corruption_and_missing_cases(self):
        ref = Path(__file__).with_name("ios-27.3-a20-pro.txt")
        reference = runtime_trace(ref, ios=True)
        rows = reference | feedback_layout()

        def check(data, baseline=reference):
            self.log.write_text("\n".join(f"TRACE_IOS family={f} case={k} value={v}"
                                          for (f, k), v in data.items()))
            with contextlib.redirect_stdout(io.StringIO()):
                return compare_runtime(self.log, baseline, feedback_spec=True)

        self.assertTrue(check(reference))  # Even a raw iOS match must obey the bound range.
        for key, value in feedback_layout().items():
            bad = value.replace(",1,1,0", ",0,1,0") if key[1].endswith("_meta") else "0,0,0,0,0"
            with self.subTest(case=key):
                self.assertTrue(check(rows | {key: bad}))
        for case in ("es3_feedback_guards", "es3_threads_acquire_1"):
            self.assertTrue(check(rows | {("gles", case): "0,0,0,0,0"}))
        del rows["gles", "es3_feedback_matrix_gap03_meta"]
        with self.assertRaises(ValueError):
            check(rows)
        rows["gles", "es3_feedback_matrix_unknown_meta"] = "2,6,1,1,0"
        with self.assertRaises(ValueError):
            check(rows, rows)  # Both traces renamed the same row.

    def test_binary_capabilities_must_match_the_actual_reload(self):
        ref = Path(__file__).with_name("ios-27.3-a20-pro.txt")
        args = [str(self.log), "--ios", str(ref), "--runtime", "--require-current"]
        rows = runtime_trace(ref, ios=True, require_current=True) | feedback_layout()
        supported = {BINARY_SUPPORT: "1,1,1,0,0", BINARY_RESTORE: "1,9,1,0,0"}
        unsupported = {BINARY_SUPPORT: "0,0,1,0,0", BINARY_RESTORE: "0,0,0,4294967295,0"}

        def run(changes, flags=("--feedback-spec", "--binary-spec")):
            self.log.write_text("\n".join(f"TRACE_IOS family={f} case={k} value={v}"
                                          for (f, k), v in (rows | changes).items()))
            with contextlib.redirect_stdout(io.StringIO()) as out:
                result = main([*args, *flags])
            return result, out.getvalue()

        self.assertEqual(run(unsupported)[0], 0)
        self.assertEqual(run(supported, ["--feedback-spec"])[0], 1)
        result, reported = run(supported)
        self.assertEqual(result, 0)
        self.assertIn("gles/es3_uniforms_binary_restore:", reported)
        self.assertIn("program binary iOS=unsupported, guest=reloaded", reported)
        for bad in ("0,9,1,0,0", "1,8,1,0,0", "1,9,0,0,0", "1,9,1,7,0", "1,9,1,0,1282",
                    unsupported[BINARY_RESTORE]):
            with self.subTest(row=bad), self.assertRaises(ValueError):
                run(supported | {BINARY_RESTORE: bad})
        with self.assertRaises(ValueError):
            run(unsupported | {BINARY_RESTORE: supported[BINARY_RESTORE]})
        self.assertEqual(run(supported | {("gles", "es3_sharing_delete"): "0,0,1,0,0"})[0], 1)

    def test_historical_runtime_not_accepted_as_current(self):
        for counts in (LEGACY_COUNTS, PREVIOUS_COUNTS, ES2_COUNTS, ES3_COUNTS, SCOPE_COUNTS, THREAD_COUNTS):
            with self.subTest(counts=counts):
                rows = [f"TRACE_IOS family={family} case=case_{i} value=1"
                        for family, count in counts.items() for i in range(count)]
                self.log.write_text("\n".join(rows))
                self.assertEqual(len(runtime_trace(self.log)), sum(counts.values()))
                with self.assertRaises(ValueError):
                    runtime_trace(self.log, require_current=True)
                self.log.write_text("\n".join(rows + ["TRACE_IOS family=gles case=extra value=1"]))
                with self.assertRaises(ValueError):
                    runtime_trace(self.log)

    def test_es3_requires_all_device_cases_even_when_counts_match(self):
        ref = Path(__file__).with_name("ios-27.3-a20-pro.txt")
        values = runtime_trace(ref, ios=True, require_current=True)
        text = ref.read_text()
        for group, count in (("context", 9), ("draw", 32), ("transfer", 42), ("layers", 32), ("scope", 12),
                             ("feedback", 40), ("threads", 20), ("sharing", 16), ("uniforms", 22),
                             ("msaa", 8), ("queries", 44), ("values", 10), ("compressed", 8)):
            prefix = f"TRACE_IOS family=gles case=es3_{group}_"
            rows = [row for row in text.splitlines() if row.startswith(prefix)]
            self.assertEqual(len(rows), count, group)
            for replacement in ("", rows[1], rows[0].replace(prefix, prefix + "renamed_")):
                with self.subTest(group=group, row=replacement), self.assertRaises(ValueError):
                    self.log.write_text(text.replace(rows[0] + "\n", replacement + "\n"))
                    compare_runtime(self.log, values)

    def test_query_indices_identify_the_same_state_on_each_device(self):
        here = Path(__file__).resolve().parent
        ios = (here / "es3_queries.inc").read_text().split("const GLenum keys[] = {")[1].split("};")[0]
        guest = (here.parents[1] / "src/arm64_session/fidelity_eagl.rs").read_text()
        guest = guest.split("fn check_queries(")[1].split("let keys = [")[1].split("];")[0]
        keys = re.findall(r"GL_(\w+),", ios)
        self.assertEqual(keys, re.findall(r"gl::(\w+),", guest))
        self.assertEqual(len(set(keys)), 18)

    @unittest.skipUnless(shutil.which("xcrun"), "requires the iPhoneOS SDK headers")
    def test_es3_core_entry_points_have_probes_on_both_sides(self):
        # Static coverage only. An implementation may advertise no binary formats.
        sdk = subprocess.run(["xcrun", "--sdk", "iphoneos", "--show-sdk-path"],
                             capture_output=True, text=True)
        if sdk.returncode:
            self.skipTest("iPhoneOS SDK unavailable")
        headers = Path(sdk.stdout.strip()) / "System/Library/Frameworks/OpenGLES.framework/Headers"

        def core(api):
            text = (headers / api / "gl.h").read_text()
            return set(re.findall(r"\b(gl[A-Z]\w+)\s*\(", text))

        added = core("ES3") - core("ES2")
        self.assertGreaterEqual(len(added), 104)
        here = Path(__file__).resolve().parent
        src = here.parents[1] / "src"
        ios = [here / "es3.m", *here.glob("es3_*.inc")]
        guest = [*src.glob("gles64/es3_*.rs"), src / "arm64_session/fidelity_eagl.rs",
                 src / "arm64_session/fidelity_threads.rs",
                 *src.glob("arm64_session/fidelity_threads/*.rs")]
        for platform, paths in (("iOS", ios), ("guest", guest)):
            code = "\n".join(path.read_text() for path in paths)
            code = re.sub(r"//[^\n]*|/\*.*?\*/|imports!\s*\{[^}]*\}", "", code, flags=re.S)
            with self.subTest(platform=platform):
                self.assertEqual(added - set(re.findall(r"\b_?(gl[A-Z]\w+)\b", code)), set())

    def test_instruction_labels_follow_every_store(self):
        source = Path(__file__).with_name("instructions.s").read_text()
        labels = source.split('.asciz "')[-1].split('"')[0].split(',')
        stores = re.findall(r'str \w+, \[x0\], #8\s*// (\w+)', source)
        self.assertEqual(stores, labels)
        self.assertEqual(len(stores), len(set(labels)))
        self.assertEqual(len(labels) * source.count(".quad "), SAMPLE_COUNTS["insn"])

    def test_instruction_rows_require_complete_unique_matching_cases(self):
        ref = Path(__file__).with_name("ios-27.3-a20-pro.txt")
        values = runtime_trace(ref, ios=True, require_current=True)
        rows = ref.read_text().splitlines()
        insn = [line for line in rows if "TRACE_IOS family=insn " in line]
        self.assertEqual(len(insn), SAMPLE_COUNTS["insn"])
        rest = [line for line in rows if "TRACE_IOS family=insn " not in line]
        for reason, changed in (("missing family", []), ("truncated", insn[:-1]),
                                ("duplicate", insn[:-1] + [insn[0]])):
            with self.subTest(reason=reason), self.assertRaises(ValueError):
                self.log.write_text("\n".join(rest + changed))
                runtime_trace(self.log)
        # A renamed case still has the right row count and all original values.
        renamed = insn[-1].replace("case=", "case=other_")
        self.log.write_text("\n".join(rest + insn[:-1] + [renamed]))
        self.assertEqual(len(runtime_trace(self.log, require_current=True)), len(values))
        with self.assertRaises(ValueError):
            compare_runtime(self.log, values)
