#!/usr/bin/env python3
"""Capture a complete run of the signed on-device MetalFidelity probe."""

import argparse
from pathlib import Path
import signal
import subprocess
import tempfile
import time

from compare import runtime_trace


def capture(device, output):
    command = ["xcrun", "devicectl", "device", "process", "launch", "--device", device,
               "--terminate-existing", "--console", "org.pomehle.MetalFidelity"]
    with tempfile.TemporaryDirectory() as work:
        console = Path(work) / "console"
        with console.open("wb") as log, subprocess.Popen(
            command, stdout=log, stderr=subprocess.STDOUT
        ) as proc:
            try:
                deadline = time.monotonic() + 45
                while proc.poll() is None and time.monotonic() < deadline:
                    if "TRACE_METAL_END " in console.read_text(errors="replace"):
                        break
                    time.sleep(0.2)
            finally:
                # devicectl --console remains attached until the probe exits.
                if proc.poll() is None:
                    proc.send_signal(signal.SIGINT)
                    try:
                        proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        proc.kill()
        lines = console.read_text(errors="replace").splitlines()
        if not any("TRACE_METAL_END " in line for line in lines):
            raise RuntimeError("No complete Metal trace. Check device unlock and developer trust.\n"
                               + "\n".join(lines[-6:]))
        runtime_trace(console, ios=True, require_current=True)
        clean = [line[line.index(marker):] for line in lines
                 for marker in ("TRACE_METAL", "TRACE_IOS ") if marker in line]
        output.write_text("\n".join(clean) + "\n")
        print(clean[0], clean[-1], sep="\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("device", help="iPhone name or ID from xcrun devicectl list devices")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    try:
        capture(args.device, args.output)
    except (RuntimeError, ValueError, OSError) as error:
        parser.exit(1, f"{error}\n")
