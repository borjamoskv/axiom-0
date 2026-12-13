"""Measure only the native cursor operation in a repeated, dependent loop."""

import os
import platform
from pathlib import Path
from statistics import median
import tempfile

from verify import CARGO, HERE, run


def main():
    cc = os.environ.get("CC", "cc")
    print(platform.machine(), run([cc, "--version"]).splitlines()[0])
    c = run(CARGO, (HERE / "advance.ax").read_text())
    with tempfile.TemporaryDirectory() as folder:
        exe = Path(folder) / "latency"
        run([cc, "-std=c99", "-O2", "-fno-lto", "-Wall", "-Wextra", "-Werror",
             "-pedantic-errors", "compare.c", "reference.c", "-x", "c", "-", "-o", exe], c)
        report = run([exe])
    print(report, end="")
    values = [[float(v) for v in row.split(",")[1:]] for row in report.splitlines()[2:]]
    if len(values) != 12 or any(len(row) != 2 for row in values):
        raise ValueError("incomplete measurements")
    compiled, reference = (median(col) for col in zip(*values))
    print(f"Median CPU ns/call including loop: generated {compiled:.3f}, reference {reference:.3f}")
    print(f"Median paired ratio generated/reference: {median(g / r for g, r in values):.3f}")


if __name__ == "__main__":
    main()
