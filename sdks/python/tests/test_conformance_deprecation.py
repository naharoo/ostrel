from __future__ import annotations

import logging
from typing import TYPE_CHECKING

import pytest

from conformance_driver.deprecation import DeprecationWarnings

if TYPE_CHECKING:
    from collections.abc import Iterator

LOG = logging.getLogger("ostrel.responder")


@pytest.fixture
def warnings() -> Iterator[DeprecationWarnings]:
    handler = DeprecationWarnings()
    sdk = logging.getLogger("ostrel")
    previous = sdk.level
    sdk.setLevel(logging.DEBUG)
    sdk.addHandler(handler)
    try:
        yield handler
    finally:
        sdk.removeHandler(handler)
        sdk.setLevel(previous)


def test_a_warning_that_says_deprecated_is_counted(warnings: DeprecationWarnings) -> None:
    LOG.warning("the node serves this sdk release only as deprecated")

    assert warnings.count == 1


def test_each_warning_that_says_deprecated_is_counted_once(warnings: DeprecationWarnings) -> None:
    LOG.warning("the node serves this sdk release only as deprecated")
    LOG.warning("the node serves this sdk release only as deprecated")

    assert warnings.count == 2


def test_an_error_that_says_deprecated_is_counted(warnings: DeprecationWarnings) -> None:
    LOG.error("deprecated")

    assert warnings.count == 1


def test_a_warning_that_does_not_say_deprecated_is_not_counted(
    warnings: DeprecationWarnings,
) -> None:
    LOG.warning("the session could not be re-authenticated: %s", "no")

    assert warnings.count == 0


def test_a_record_below_warning_that_says_deprecated_is_not_counted(
    warnings: DeprecationWarnings,
) -> None:
    LOG.info("deprecated")
    LOG.debug("deprecated")

    assert warnings.count == 0


def test_the_message_is_read_after_its_arguments_are_filled_in(
    warnings: DeprecationWarnings,
) -> None:
    LOG.warning("release %s", "deprecated")

    assert warnings.count == 1


def test_a_warning_of_another_logger_that_says_deprecated_is_not_counted(
    warnings: DeprecationWarnings,
) -> None:
    logging.getLogger("grpc").warning("a setting is deprecated")

    assert warnings.count == 0
