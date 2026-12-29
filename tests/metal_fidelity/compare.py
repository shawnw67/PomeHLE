#!/usr/bin/env python3
"""Compare hardware observations, never substitute the test's expected column."""
import argparse
import re
from pathlib import Path


PASS_CASES = {"pass_red", "pass_load", "pass_green"}


def trace(path, *, ios=False, require_current=False):
    text = path.read_text(errors="replace")
    rows = re.findall(r"TRACE_METAL case=(\w+) value=(\d+) expected=(\d+)", text)
    cases = {k: (int(v), int(e)) for k, v, e in rows}
    # Only historical runs may lack the entire group of three render-pass probes.
    extra = cases.keys() & PASS_CASES
    if len(cases) != len(rows) or len(cases.keys() - PASS_CASES) != 46:
        raise ValueError(f"{path}: expected 46 unique base observations")
    if (require_current or extra) and extra != PASS_CASES:
        raise ValueError(f"{path}: incomplete render-pass observations")
    if ios:
        sources = re.findall(r"TRACE_METAL_SOURCE platform=(\S+)", text)
        end = re.findall(r"TRACE_METAL_END completed=(\d+) cases=(\d+)", text)
        if sources != ["ios-device"] or end != [("1", str(len(cases)))]:
            raise ValueError(f"{path}: expected one complete physical iOS device run")
    return cases


LEGACY_COUNTS = {"arm64": 1458, "abi": 20, "gles": 58}
PREVIOUS_COUNTS = {"arm64": 1584, "abi": 58, "gles": 187}
ES2_COUNTS = {"arm64": 1584, "abi": 58, "gles": 302, "insn": 608}
ES3_COUNTS = {"arm64": 1584, "abi": 58, "gles": 417, "insn": 992}
SAMPLE_COUNTS = {"arm64": 1584, "abi": 58, "gles": 429, "insn": 1152}


def runtime_trace(path, *, ios=False, require_current=False):
    """Reject interrupted captures, mixed runs and accidental filter misses."""
    if ios:
        trace(path, ios=True, require_current=True)
    rows = {}
    counts = dict.fromkeys(SAMPLE_COUNTS, 0)
    for line in path.read_text(errors="replace").splitlines():
        if "test result: FAILED" in line or "panicked at " in line:
            raise ValueError(f"{path}: failed test run")
        if "TRACE_IOS " not in line:
            continue
        row = re.search(r"TRACE_IOS family=(\w+) case=(\w+) value=(\S+)$", line)
        if not row:
            raise ValueError(f"{path}: malformed runtime observation")
        family, case, value = row.groups()
        if family not in counts or (family, case) in rows or (ios and value == "missing"):
            raise ValueError(f"{path}: unexpected, duplicate or missing {family}/{case}")
        rows[family, case] = value
        counts[family] += 1
    observed = {k: v for k, v in counts.items() if v}
    if observed != SAMPLE_COUNTS and (require_current or observed not in (ES2_COUNTS, ES3_COUNTS, PREVIOUS_COUNTS, LEGACY_COUNTS)):
        raise ValueError(f"{path}: incomplete runtime observations {counts}")
    return rows


def compare_runtime(path, reference):
    values = runtime_trace(path)
    if values.keys() != reference.keys():
        raise ValueError(f"{path}: different runtime case sets")
    failed = [k for k, v in values.items() if v != reference[k]]
    for family in dict.fromkeys(key[0] for key in reference):
        count = sum(key[0] == family for key in reference)
        total = sum(key[0] == family for key in failed)
        print(f"{path}: {family} {total}/{count} mismatches")
    for key in failed:
        print(f"  {'/'.join(key)}: got {values[key]}, reference {reference[key]}")
    return bool(failed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("guest", type=Path)
    parser.add_argument("--ios", type=Path, help="stdout from MetalFidelity.app on a physical iOS device")
    parser.add_argument("--before", type=Path, help="optional baseline from the same probe")
    parser.add_argument("--require-current", action="store_true", help="reject historical suites")
    parser.add_argument("--runtime", action="store_true", help="compare ARM64, ABI and GLES rows")
    args = parser.parse_args()
    if args.runtime:
        if not args.ios:
            parser.error("--runtime requires a physical --ios reference")
        reference = runtime_trace(args.ios, ios=True, require_current=args.require_current)
        if args.before:
            compare_runtime(args.before, reference)
        return int(compare_runtime(args.guest, reference))
    current = trace(args.guest, require_current=args.require_current)
    if args.ios:
        reference = {k: v for k, (v, _) in trace(args.ios, ios=True).items()}
        print("Reference: recorded iOS device values")
    else:
        reference = {k: e for k, (_, e) in current.items()}
        print("Reference: probe expectations only (no physical iOS trace)")
    if current.keys() != reference.keys():
        raise ValueError("Guest and reference cover different cases")
    for path in filter(None, [args.before, args.guest]):
        values = current if path == args.guest else trace(path)
        if values.keys() == reference.keys() - PASS_CASES and PASS_CASES <= reference.keys():
            print(f"{path}: three render-pass probes were not recorded in the baseline")
        elif values.keys() != reference.keys():
            raise ValueError(f"{path}: different case sets")
        if any(values[k][1] != current[k][1] for k in values):
            raise ValueError(f"{path}: probe expectations changed")
        failed = [k for k, (v, _) in values.items() if v != reference[k]]
        print(f"{path}: {len(failed)}/{len(values)} mismatches")
        for k in failed:
            print(f"  {k}: got {values[k][0]}, reference {reference[k]}")
    return int(bool(failed))


if __name__ == "__main__":
    raise SystemExit(main())
