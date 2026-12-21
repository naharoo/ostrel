"""Every tree a script generates is excluded from the formatter by name, not by version control."""

from __future__ import annotations

import re
import tomllib
from pathlib import Path

PACKAGE = Path(__file__).resolve().parents[1]
BUILD_FIXTURES = PACKAGE / "scripts/build-fixtures.sh"


def _generated_trees() -> set[str]:
    """Where `build-fixtures.sh` writes, read from the script rather than listed here."""
    script = BUILD_FIXTURES.read_text(encoding="utf-8").replace('"', "")
    assigned = dict(re.findall(r"^(\w+)=(\S+)$", script, re.MULTILINE))
    written_to = [value for name, value in assigned.items() if f"--python_out=${name}" in script]
    assert written_to, (
        f"no `--python_out` target was found in {BUILD_FIXTURES.name}: "
        f"the rule below would ask about nothing"
    )
    return {value.replace("$fixtures/", "fixtures/") for value in written_to}


def test_the_formatter_is_told_about_the_generated_trees_by_name() -> None:
    """`protoc` does not write formatted code, and the exclusion cannot come from `.gitignore`.

    Ruff reads `.gitignore` only where it finds a repository, so a generated tree excluded by
    version control alone is judged wherever there is none — which is every build from an archive,
    the one kind of build whose figures name a commit exactly.
    """
    config = tomllib.loads((PACKAGE / "pyproject.toml").read_text(encoding="utf-8"))
    excluded = config["tool"]["ruff"]["extend-exclude"]

    for tree in _generated_trees():
        assert tree in excluded, (
            f"`{tree}` is generated and is not in ruff's extend-exclude, so it is judged wherever "
            f".gitignore is not read: {excluded}"
        )
