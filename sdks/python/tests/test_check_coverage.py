"""The coverage check against reports it is given: what it refuses, what it permits, and that it
refuses a report it found no file in. A check that passes when it measured nothing cannot be told
from one that measured every file and found each fully covered."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "check-coverage.py"

COVERED = """<?xml version="1.0" ?>
<coverage><packages><package><classes>
<class filename="ostrel/call.py" line-rate="1" branch-rate="1"/>
</classes></package></packages></coverage>
"""

PARTLY = """<?xml version="1.0" ?>
<coverage><packages><package><classes>
<class filename="ostrel/call.py" line-rate="0.9" branch-rate="1"/>
</classes></package></packages></coverage>
"""

NOTHING = """<?xml version="1.0" ?>
<coverage><packages></packages></coverage>
"""


def checking(tmp_path: Path, report: str) -> subprocess.CompletedProcess[str]:
    path = tmp_path / "coverage.xml"
    path.write_text(report, encoding="utf-8")
    return subprocess.run(  # noqa: S603
        [sys.executable, "-I", str(SCRIPT), str(path)],
        capture_output=True,
        text=True,
        check=False,
    )


def test_a_report_whose_every_file_is_fully_covered_passes(tmp_path: Path) -> None:
    done = checking(tmp_path, COVERED)
    assert done.returncode == 0
    assert "1 of them" in done.stdout


def test_a_file_a_test_does_not_reach_is_refused_by_name(tmp_path: Path) -> None:
    done = checking(tmp_path, PARTLY)
    assert done.returncode == 1
    assert "ostrel/call.py" in done.stderr


def test_a_report_holding_no_file_is_refused_rather_than_reported_covered(tmp_path: Path) -> None:
    done = checking(tmp_path, NOTHING)
    assert done.returncode == 1
    assert "no file" in done.stderr
