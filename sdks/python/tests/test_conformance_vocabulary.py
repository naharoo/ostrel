"""What the driver accepts as a command's arguments, and what it refuses.

The vocabulary used to say an argument a command does not list "is ignored". In a conformance suite
that turns "this port does not implement the primitive" into "this port passes": a scenario written
for `began` would play unchanged, and silently, on a driver that never learnt it. So an argument the
driver does not understand is refused, by name, with the command that carried it.
"""

from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING, Any

from conformance_driver.clock import ManualClock
from conformance_driver.driver import COMMANDS, Driver
from conformance_driver.shapes import DriverError
from conformance_driver.vocabulary import ARGUMENTS, unknown_argument
from ostrel import waits
from support.aio import async_test, bounded

if TYPE_CHECKING:
    from conformance_driver.raw import Command

HEARTBEAT = waits.SESSION_HEARTBEAT.name


def test_an_argument_a_command_does_not_list_is_named_with_its_command() -> None:
    found = unknown_argument("asleep", {"id": 1, "cmd": "asleep", "wait": HEARTBEAT, "begun": 2})

    assert found is not None
    assert "`begun`" in found
    assert "`asleep`" in found


def test_the_envelope_and_a_trace_are_arguments_of_every_command() -> None:
    for name in ARGUMENTS:
        assert unknown_argument(name, {"id": 7, "cmd": name, "trace": {}}) is None, name


def test_a_command_the_vocabulary_does_not_name_is_left_to_the_dispatcher() -> None:
    assert unknown_argument("not_a_command", {"cmd": "not_a_command", "anything": 1}) is None


def test_every_command_the_driver_dispatches_has_a_row() -> None:
    assert set(ARGUMENTS) == set(COMMANDS)


@async_test
async def test_an_unknown_argument_is_refused_before_the_command_runs() -> None:
    error = await _refusal_of({"cmd": "waits", "of": "everything"})

    assert error["kind"] == "argument"
    assert "`of`" in error["message"]
    assert "`waits`" in error["message"]


@async_test
async def test_a_wait_is_settled_by_the_timers_that_began_in_all_not_by_those_asleep_now() -> None:
    clock = ManualClock()
    time = clock.time()

    first = asyncio.ensure_future(time.sleep_until(waits.SESSION_HEARTBEAT, time.now() + 10.0))
    await clock.settled(HEARTBEAT, 1)
    first.cancel()
    await bounded("the dropped timer", asyncio.gather(first, return_exceptions=True))

    assert clock.asleep(HEARTBEAT) == 0, "the dropped timer is no longer asleep"
    await bounded("the timer that began", clock.begun(HEARTBEAT, 1))

    second = asyncio.ensure_future(time.sleep_until(waits.SESSION_HEARTBEAT, time.now() + 10.0))
    await bounded("the second timer that began", clock.begun(HEARTBEAT, 2))

    assert clock.began(HEARTBEAT) == 2
    assert clock.ended(HEARTBEAT) == 0
    second.cancel()
    await bounded("the second dropped timer", asyncio.gather(second, return_exceptions=True))


@async_test
async def test_an_asleep_that_asks_for_both_count_and_began_is_refused() -> None:
    error = await _refusal_of({"cmd": "asleep", "wait": HEARTBEAT, "count": 1, "began": 1})

    assert error["kind"] == "argument"
    assert error["message"] == "`count` and `began` are alternatives"


@async_test
async def test_an_asleep_whose_began_is_not_a_positive_whole_number_is_refused() -> None:
    for value in (0, -1, 1.5, "2", True, None):
        error = await _refusal_of({"cmd": "asleep", "wait": HEARTBEAT, "began": value})

        assert error["kind"] == "argument", value
        assert error["message"] == "`began` is a positive whole number", value


async def _refusal_of(command: Command) -> dict[str, Any]:
    """The error a driver of its own answers `command` with, failing when it answers `ok`."""
    driver = Driver()
    try:
        shape = await bounded(str(command), driver.run(str(command["cmd"]), command))
    except DriverError as error:
        return error.payload
    finally:
        await driver.close()
    message = f"{command} was answered {shape}"
    raise AssertionError(message)
