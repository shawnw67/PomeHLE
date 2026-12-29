"""Synthetic parser fixtures only. Actual comparisons require device logs."""
import contextlib
import io
import tempfile
import unittest
from pathlib import Path

from compare import (
    ES3_COUNTS, ES2_COUNTS, LEGACY_COUNTS, PASS_CASES, PREVIOUS_COUNTS, SAMPLE_COUNTS,
    compare_runtime, runtime_trace, trace,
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

    def test_historical_runtime_not_accepted_as_current(self):
        for counts in (LEGACY_COUNTS, PREVIOUS_COUNTS, ES2_COUNTS, ES3_COUNTS):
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
        for group, count in (("context", 9), ("draw", 32), ("transfer", 42), ("layers", 32), ("scope", 12)):
            prefix = f"TRACE_IOS family=gles case=es3_{group}_"
            rows = [row for row in text.splitlines() if row.startswith(prefix)]
            self.assertEqual(len(rows), count, group)
            for replacement in ("", rows[1], rows[0].replace(prefix, prefix + "renamed_")):
                with self.subTest(group=group, row=replacement), self.assertRaises(ValueError):
                    self.log.write_text(text.replace(rows[0] + "\n", replacement + "\n"))
                    compare_runtime(self.log, values)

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
