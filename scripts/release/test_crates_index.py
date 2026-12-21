"""Tests of the read-back of crates_index.py over crafted Cargo.lock files: the lock a consumer would hold if each
rule were broken, without a cargo run, so that each rule is shown to fail on its own.
Run: python3 -I -m unittest discover -s scripts/release -p 'test_*.py'
"""

import tempfile
import unittest
from pathlib import Path

import crates_index

SOURCE = "sparse+https://ostrel-local.invalid/"
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
NAMES = {"ostrel-gateway-proto", "ostrel-sdk", "ostrel-codegen"}


def package(name, source=None, version="0.1.0"):
    lines = ["[[package]]", f'name = "{name}"', f'version = "{version}"']
    if source is not None:
        lines.append(f'source = "{source}"')
    return "\n".join(lines)


def lock_of(*packages):
    return "version = 4\n\n" + "\n\n".join(packages) + "\n"


def read_back(text, source=SOURCE, names=NAMES):
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "Cargo.lock"
        path.write_text(text)
        return crates_index.check_lock(path, source, names)


def resolved(**overrides):
    """The lock of a consumer whose three crates come from the local index, with `overrides` replacing a name's
    package block."""
    blocks = {
        "consumer": package("consumer", version="0.0.0"),
        "ostrel-gateway-proto": package("ostrel-gateway-proto", SOURCE),
        "ostrel-sdk": package("ostrel-sdk", SOURCE),
        "ostrel-codegen": package("ostrel-codegen", SOURCE),
        "serde": package("serde", CRATES_IO, "1.0.0"),
    }
    blocks.update(overrides)
    return lock_of(*[block for block in blocks.values() if block is not None])


class CheckLockTest(unittest.TestCase):
    def test_a_lock_that_resolves_the_three_from_the_index_has_no_problem(self):
        self.assertEqual(read_back(resolved()), [])

    def test_a_named_crate_from_crates_io_is_refused(self):
        problems = read_back(resolved(**{"ostrel-sdk": package("ostrel-sdk", CRATES_IO)}))
        self.assertEqual(
            problems,
            [f"ostrel-sdk@=0.1.0: resolved from {CRATES_IO}, not from the local index"],
        )

    def test_a_named_crate_from_a_path_is_refused(self):
        problems = read_back(resolved(**{"ostrel-sdk": package("ostrel-sdk")}))
        self.assertEqual(problems, ["ostrel-sdk@=0.1.0: resolved from a path, not from the local index"])

    def test_a_named_crate_from_a_git_source_is_refused(self):
        git = "git+https://example.invalid/ostrel#abc"
        problems = read_back(resolved(**{"ostrel-codegen": package("ostrel-codegen", git)}))
        self.assertEqual(problems, [f"ostrel-codegen@=0.1.0: resolved from {git}, not from the local index"])

    def test_another_crate_from_the_local_index_is_refused(self):
        problems = read_back(resolved(serde=package("serde", SOURCE, "1.0.0")))
        self.assertEqual(
            problems,
            [
                "serde: resolved from the local index, which holds only "
                "ostrel-codegen, ostrel-gateway-proto, ostrel-sdk"
            ],
        )

    def test_a_third_party_crate_from_a_path_is_refused(self):
        problems = read_back(resolved(serde=package("serde", None, "1.0.0")))
        self.assertEqual(problems, ["serde: resolved from a path"])

    def test_a_named_crate_missing_from_the_lock_is_refused(self):
        problems = read_back(resolved(**{"ostrel-codegen": None}))
        self.assertEqual(problems, ["ostrel-codegen: not in the resolution"])

    def test_every_missing_name_is_reported_in_order(self):
        problems = read_back(resolved(**{"ostrel-codegen": None, "ostrel-sdk": None}))
        self.assertEqual(
            problems,
            ["ostrel-codegen: not in the resolution", "ostrel-sdk: not in the resolution"],
        )


if __name__ == "__main__":
    unittest.main()
