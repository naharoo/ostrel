"""The range of runtime versions a generated stub declares, and the check at its import."""

from __future__ import annotations

import json
from pathlib import Path

import pytest

import ostrel
from ostrel.runtime_range import Admission, IncompatibleRuntimeError, admission

REPOSITORY = Path(__file__).resolve().parents[3]
VECTORS = json.loads(
    (REPOSITORY / "sdks/conformance/vectors/runtime-range.json").read_text(encoding="utf-8")
)["cases"]
GOLDEN = REPOSITORY / "crates/ostrel-codegen/tests/golden/python/acme/orders/v1/orders_ostrel.py"


def test_the_vectors_are_the_eighty_five_the_rust_sdk_is_pinned_to() -> None:
    assert len(VECTORS) == 85
    assert {case["expected"] for case in VECTORS} == {
        "admitted",
        "outside",
        "malformed_range",
        "malformed_runtime",
    }


@pytest.mark.parametrize("case", VECTORS, ids=lambda case: f"{case['required']}|{case['runtime']}")
def test_a_range_admits_a_runtime_as_every_other_runtime_says(case: dict[str, str]) -> None:
    assert admission(case["required"], case["runtime"]).value == case["expected"]


def test_the_admissions_are_exactly_the_four_the_vectors_name() -> None:
    assert {member.value for member in Admission} == {
        "admitted",
        "outside",
        "malformed_range",
        "malformed_runtime",
    }


def test_a_range_the_runtime_is_in_is_admitted_silently() -> None:
    ostrel.require_runtime(f"^{ostrel.SDK_VERSION}")


@pytest.mark.parametrize(
    ("required", "message"),
    [
        ("^99.0.0", "needs another version"),
        ("~0.1.0", "declares no runtime range"),
        ("", "declares no runtime range"),
    ],
)
def test_a_range_the_runtime_is_not_in_fails_with_the_error_of_the_runtime(
    required: str, message: str
) -> None:
    with pytest.raises(IncompatibleRuntimeError, match=message) as raised:
        ostrel.require_runtime(required)
    assert raised.value.required == required
    assert raised.value.runtime == ostrel.SDK_VERSION
    assert ostrel.IncompatibleRuntimeError is IncompatibleRuntimeError


def test_a_runtime_without_a_version_fails_with_the_error_of_the_runtime(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setattr("ostrel.runtime_range.SDK_VERSION", "latest")
    with pytest.raises(IncompatibleRuntimeError, match="has no version"):
        ostrel.require_runtime("^0.1.0")


def golden_check(required: str) -> str:
    """The lines of the golden stub that declare and check its range, with `required` in place."""
    lines = GOLDEN.read_text(encoding="utf-8").splitlines()
    declared = next(line for line in lines if line.startswith("REQUIRED_RUNTIME"))
    check = next(line for line in lines if line.startswith("_sdk.require_runtime("))
    return f"import ostrel as _sdk\n{declared.split('=')[0]}= {required!r}\n{check}\n"


def test_the_check_the_golden_stub_makes_admits_the_runtime_it_was_generated_for() -> None:
    exec(compile(golden_check(f"^{ostrel.SDK_VERSION}"), "golden", "exec"), {})  # noqa: S102


def test_a_golden_stub_edited_to_need_ninety_nine_fails_at_its_import() -> None:
    with pytest.raises(IncompatibleRuntimeError, match="needs another version"):
        exec(compile(golden_check("^99.0.0"), "golden", "exec"), {})  # noqa: S102


@pytest.mark.parametrize(
    ("required", "runtime", "expected"),
    [
        ("^18446744073709551615.0.0", "18446744073709551615.0.0", Admission.ADMITTED),
        ("^18446744073709551616.0.0", "1.0.0", Admission.MALFORMED_RANGE),
        ("^1.0.0", "18446744073709551616.0.0", Admission.MALFORMED_RUNTIME),
        ("^1.0.0-2", "1.0.0-01", Admission.ADMITTED),
        ("^1.0.0-01", "1.0.0-2", Admission.OUTSIDE),
    ],
)
def test_a_number_beyond_sixty_four_bits_is_no_version_and_numeric_identifiers_go_by_length_first(
    required: str, runtime: str, expected: Admission
) -> None:
    assert admission(required, runtime) is expected
