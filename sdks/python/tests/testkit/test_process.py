"""A node run from a local binary: the command, the ports it says it bound, and how it ends."""

from __future__ import annotations

import json
import signal
import subprocess
import sys
import threading
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING

import pytest

from ostrel.testkit import (
    BinaryNotRunnableError,
    BinaryStarter,
    Endpoints,
    ExitedBeforeReadyError,
    NodeSource,
    NodeStartError,
    NotReadyInTimeError,
    PortsNotNamedError,
    SourceKind,
    spawn_process,
)

if TYPE_CHECKING:
    from collections.abc import Iterator

BINARY = NodeSource(SourceKind.BINARY, "/opt/ostrel")


def logged(msg: str, **fields: str) -> str:
    return json.dumps({"level": "INFO", "msg": msg, **fields}) + "\n"


def bound(port: str, address: str, listener: str | None = None) -> str:
    extra = {} if listener is None else {"listener": listener}
    return logged("this node bound a port", port=port, address=address, **extra)


READY = logged("this node is ready")
STARTED = [
    "OSTREL DEV MODE. THIS NODE IS NOT SECURE\n",
    bound("ops", "127.0.0.1:9001"),
    bound("control", "127.0.0.1:39487"),
    bound("listener", "127.0.0.1:7710", "dev-http"),
    bound("listener", "127.0.0.1:35559", "dev"),
    '{"msg": "not a bound port"}\n',
    "[1, 2]\n",
    READY,
]


@dataclass
class FakeProcess:
    lines: list[str]
    status: int = 0
    held: bool = False
    stubborn: bool = False
    released: threading.Event = field(default_factory=threading.Event)
    terminated: bool = False
    killed: bool = False
    waits: list[float | None] = field(default_factory=list)

    @property
    def stdout(self) -> Iterator[str]:
        yield from self.lines
        if self.held:
            self.released.wait()

    def terminate(self) -> None:
        self.terminated = True
        if not self.stubborn:
            self.released.set()

    def kill(self) -> None:
        self.killed = True
        self.released.set()

    def wait(self, timeout: float | None = None) -> int:
        self.waits.append(timeout)
        if self.stubborn and not self.killed:
            raise subprocess.TimeoutExpired("ostrel", timeout or 0)
        return self.status


@dataclass
class FakeSpawn:
    process: FakeProcess | None = None
    refusal: OSError | None = None
    argv: list[str] = field(default_factory=list)
    config: str = ""

    def __call__(self, argv: list[str]) -> FakeProcess:
        self.argv = argv
        self.config = Path(argv[argv.index("--config") + 1]).read_text(encoding="utf-8")
        if self.refusal is not None:
            raise self.refusal
        assert self.process is not None
        return self.process


def starter(spawn: FakeSpawn, ready_within: float = 5.0) -> BinaryStarter:
    return BinaryStarter(spawn=spawn, ready_within=ready_within, stop_within=5.0)


def test_a_node_that_says_it_is_ready_has_the_ports_it_said_it_bound() -> None:
    spawn = FakeSpawn(FakeProcess(STARTED))

    running = starter(spawn).start(BINARY)

    assert running.endpoints == Endpoints("127.0.0.1", 35559, 39487)
    running.stop()


def test_the_binary_runs_dev_on_port_zero_with_a_config_it_wrote() -> None:
    spawn = FakeSpawn(FakeProcess(STARTED))

    starter(spawn).start(BINARY).stop()

    assert spawn.argv[:2] == ["/opt/ostrel", "dev"]
    assert spawn.argv[spawn.argv.index("--data-bind") + 1] == "127.0.0.1:0"
    assert spawn.argv[spawn.argv.index("--control-bind") + 1] == "127.0.0.1:0"
    assert spawn.argv[spawn.argv.index("--log-format") + 1] == "json"
    assert spawn.config == (
        "cluster:\n"
        "  name: testkit\n"
        "backend:\n"
        "  kind: memory\n"
        "listeners:\n"
        "  - name: dev\n"
        "    kind: grpc\n"
        "    bind: 127.0.0.1:0\n"
        "  - name: dev-http\n"
        "    kind: http\n"
        "    bind: 127.0.0.1:0\n"
        "    serve_oauth: true\n"
        "control:\n"
        "  bind: 127.0.0.1:0\n"
        "ops:\n"
        "  bind: 127.0.0.1:0\n"
    )


def test_a_node_that_exits_before_it_is_ready_fails_with_its_status_and_all_its_output() -> None:
    process = FakeProcess(["error: unexpected argument '--data-bind' found\n", "usage\n"], status=2)

    with pytest.raises(ExitedBeforeReadyError) as raised:
        starter(FakeSpawn(process)).start(BINARY)

    assert (raised.value.status, raised.value.output) == (
        2,
        "error: unexpected argument '--data-bind' found\nusage",
    )
    assert raised.value.reason == (
        "it exited with status 2 before it said it was ready; its output:\n"
        "error: unexpected argument '--data-bind' found\n"
        "usage"
    )


def test_a_node_that_says_nothing_within_the_bound_is_killed_and_the_failure_says_so() -> None:
    process = FakeProcess(["banner\n"], held=True)

    with pytest.raises(NotReadyInTimeError) as raised:
        starter(FakeSpawn(process), ready_within=0.05).start(BINARY)

    assert (raised.value.within, raised.value.output) == (0.05, "banner")
    assert raised.value.reason == (
        "it did not say it was ready within 0.05 s; its output so far:\nbanner"
    )
    assert process.killed


def test_a_node_that_is_ready_without_naming_both_ports_fails() -> None:
    process = FakeProcess([bound("control", "127.0.0.1:39487"), READY])

    with pytest.raises(PortsNotNamedError) as raised:
        starter(FakeSpawn(process)).start(BINARY)

    assert raised.value.output == bound("control", "127.0.0.1:39487") + READY.rstrip()
    assert raised.value.reason == (
        "it said it was ready without naming the ports it bound for the listener `dev` "
        "and the control port; its output:\n" + bound("control", "127.0.0.1:39487") + READY.rstrip()
    )


def test_a_binary_that_cannot_be_run_fails_with_the_operating_system_s_reason() -> None:
    spawn = FakeSpawn(refusal=FileNotFoundError(2, "No such file or directory", "/opt/ostrel"))

    with pytest.raises(BinaryNotRunnableError) as raised:
        starter(spawn).start(BINARY)

    assert isinstance(raised.value.cause, FileNotFoundError)
    assert raised.value.reason == (
        "the binary cannot be run: [Errno 2] No such file or directory: '/opt/ostrel'"
    )


def test_the_config_is_removed_when_the_node_fails_to_start_and_when_it_stops() -> None:
    failing = FakeSpawn(FakeProcess([], status=1))
    with pytest.raises(ExitedBeforeReadyError):
        starter(failing).start(BINARY)
    assert not Path(failing.argv[failing.argv.index("--config") + 1]).exists()

    spawn = FakeSpawn(FakeProcess(STARTED))
    running = starter(spawn).start(BINARY)
    config = Path(spawn.argv[spawn.argv.index("--config") + 1])
    assert config.exists()
    running.stop()
    assert not config.exists()


def test_stopping_terminates_the_node_and_waits_for_it() -> None:
    process = FakeProcess(STARTED)

    starter(FakeSpawn(process)).start(BINARY).stop()

    assert process.terminated
    assert not process.killed
    assert process.waits == [5.0]


def test_a_node_that_ignores_the_termination_is_killed() -> None:
    process = FakeProcess(STARTED, stubborn=True)

    starter(FakeSpawn(process)).start(BINARY).stop()

    assert process.terminated
    assert process.killed
    assert process.waits == [5.0, None]


def test_the_binary_of_another_source_is_refused() -> None:
    other = NodeSource(SourceKind.IMAGE, "ostrel:dev")

    with pytest.raises(ValueError, match="binary starter") as raised:
        starter(FakeSpawn()).start(other)

    assert str(raised.value) == (
        "a binary starter runs `OSTREL_BIN` only, not `OSTREL_IMAGE` (`ostrel:dev`)"
    )


def test_a_real_process_gives_its_lines_and_its_status() -> None:
    process = spawn_process(
        [
            sys.executable,
            "-c",
            "import sys; print('out', flush=True); print('err', file=sys.stderr, flush=True)",
        ]
    )

    lines = list(process.stdout)
    status = process.wait(30.0)

    assert (lines, status) == (["out\n", "err\n"], 0)


def test_a_real_process_can_be_terminated_and_killed() -> None:
    process = spawn_process(
        [sys.executable, "-c", "import time; print('up', flush=True); time.sleep(600)"]
    )
    assert next(iter(process.stdout)) == "up\n"

    process.terminate()
    assert list(process.stdout) == []
    terminated = process.wait(30.0)
    other = spawn_process(
        [sys.executable, "-c", "import time; print('up', flush=True); time.sleep(600)"]
    )
    assert next(iter(other.stdout)) == "up\n"
    other.kill()
    assert list(other.stdout) == []

    assert terminated == -signal.SIGTERM
    assert other.wait(30.0) == -signal.SIGKILL
