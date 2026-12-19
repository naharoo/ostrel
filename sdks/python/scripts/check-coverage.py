"""Fails when a file of the package has a line or a branch no test reaches.

Reads the coverage.xml the test run wrote. Usage: scripts/check-coverage.py [coverage.xml]
"""

from __future__ import annotations

import sys
import xml.etree.ElementTree as ET  # noqa: S405
from pathlib import Path

THRESHOLD = 1.0


def main(path: str) -> int:
    root = ET.parse(Path(path)).getroot()  # noqa: S314
    below = []
    for element in root.iter("class"):
        lines = float(element.get("line-rate", "1"))
        branches = float(element.get("branch-rate", "1"))
        if min(lines, branches) < THRESHOLD:
            below.append((element.get("filename", "?"), lines, branches))
    for name, lines, branches in below:
        sys.stderr.write(f"{name}: lines {lines:.1%}, branches {branches:.1%}\n")
    if below:
        sys.stderr.write(f"coverage: {len(below)} file(s) below {THRESHOLD:.0%}\n")
        return 1
    sys.stdout.write("coverage: every file is fully covered\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1] if len(sys.argv) > 1 else "coverage.xml"))
