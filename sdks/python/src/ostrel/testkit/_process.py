"""A node run from a local binary: on ports it picks itself, ready when it says so."""

from __future__ import annotations

import json
import queue
import shutil
import subprocess
import tempfile
import threading
import time
from pathlib import Path
from typing import IO, TYPE_CHECKING, Protocol, cast

from ostrel.testkit._source import SourceKind
from ostrel.testkit._starting import Endpoints, NodeStartError

if TYPE_CHECKING:
    from collections.abc import Callable, Iterable, Iterator

    from ostrel.testkit._source import NodeSource
    from ostrel.testkit._starting import RunningNode

LOOPBACK = "127.0.0.1"
BOUND_PORT = "this node bound a port"
READY = "this node is ready"
DATA_LISTENER = "dev"

CONFIG = """\
cluster:
  name: testkit
backend:
  kind: memory
listeners:
  - name: dev
    kind: grpc
    bind: 127.0.0.1:0
  - name: dev-http
    kind: http
    bind: 127.0.0.1:0
    serve_oauth: true
control:
  bind: 127.0.0.1:0
ops:
  bind: 127.0.0.1:0
"""
"""The config a binary runs on: every bind on port zero, so that nodes of one machine never
collide. A dev node ignores the rest of a config file."""


class Process(Protocol):
    @property
    def stdout(self) -> Iterable[str]: ...

    def terminate(self) -> None: ...

    def kill(self) -> None: ...

    def wait(self, timeout: float | None = None) -> int: ...


class _Popen:
    def __init__(self, popen: subprocess.Popen[str]) -> None:
        self._popen = popen
        self._lines = self._read()

    def _read(self) -> Iterator[str]:
        with cast("IO[str]", self._popen.stdout) as output:
            yield from output

    @property
    def stdout(self) -> Iterable[str]:
        return self._lines

    def terminate(self) -> None:
        self._popen.terminate()

    def kill(self) -> None:
        self._popen.kill()

    def wait(self, timeout: float | None = None) -> int:
        return self._popen.wait(timeout)


def spawn_process(argv: list[str]) -> Process:
    """Runs `argv` with its error output joined to its output, read as text."""
    return _Popen(
        subprocess.Popen(  # noqa: S603
            argv,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
    )


def _pump(lines: Iterable[str], into: queue.Queue[str | None]) -> None:
    try:
        for line in lines:
            into.put(line)
    finally:
        into.put(None)


class _Ports:
    def __init__(self) -> None:
        self.data: int | None = None
        self.control: int | None = None

    def note(self, line: str) -> bool:
        """Takes in one line of the node's log; answers whether it said the node is ready."""
        try:
            event = json.loads(line)
        except ValueError:
            return False
        if not isinstance(event, dict):
            return False
        if event.get("msg") == READY:
            return True
        if event.get("msg") == BOUND_PORT:
            port = int(str(event["address"]).rpartition(":")[2])
            if event.get("port") == "control":
                self.control = port
            elif event.get("port") == "listener" and event.get("listener") == DATA_LISTENER:
                self.data = port
        return False


class RunningBinary:
    """A node of a local binary that said it was ready."""

    def __init__(
        self,
        process: Process,
        reader: threading.Thread,
        directory: Path,
        endpoints: Endpoints,
        stop_within: float,
    ) -> None:
        self._process = process
        self._reader = reader
        self._directory = directory
        self.endpoints = endpoints
        self._stop_within = stop_within

    def stop(self) -> None:
        """Asks the node to terminate, kills it if it does not within the bound, and removes
        what the start wrote."""
        self._process.terminate()
        try:
            self._process.wait(self._stop_within)
        except subprocess.TimeoutExpired:
            self._process.kill()
            self._process.wait()
        self._reader.join(self._stop_within)
        shutil.rmtree(self._directory, ignore_errors=True)


class BinaryStarter:
    """Runs `OSTREL_BIN` as `ostrel dev`."""

    def __init__(
        self,
        *,
        spawn: Callable[[list[str]], Process] = spawn_process,
        ready_within: float = 60.0,
        stop_within: float = 30.0,
    ) -> None:
        self._spawn = spawn
        self._ready_within = ready_within
        self._stop_within = stop_within

    def start(self, source: NodeSource) -> RunningNode:
        if source.kind is not SourceKind.BINARY:
            message = f"a binary starter runs `OSTREL_BIN` only, not {source.describe()}"
            raise ValueError(message)
        directory = Path(tempfile.mkdtemp(prefix="ostrel-testkit-"))
        config = directory / "ostrel.yaml"
        config.write_text(CONFIG, encoding="utf-8")
        argv = [
            source.reference,
            "dev",
            "--config",
            str(config),
            "--data-bind",
            f"{LOOPBACK}:0",
            "--control-bind",
            f"{LOOPBACK}:0",
            "--log-format",
            "json",
        ]
        try:
            process = self._spawn(argv)
        except OSError as error:
            shutil.rmtree(directory, ignore_errors=True)
            message = f"the binary cannot be run: {error}"
            raise NodeStartError(message) from error
        lines: queue.Queue[str | None] = queue.Queue()
        reader = threading.Thread(target=_pump, args=(process.stdout, lines), daemon=True)
        reader.start()
        try:
            endpoints = self._until_ready(process, lines)
        except BaseException:
            process.kill()
            reader.join(self._stop_within)
            shutil.rmtree(directory, ignore_errors=True)
            raise
        return RunningBinary(process, reader, directory, endpoints, self._stop_within)

    def _until_ready(self, process: Process, lines: queue.Queue[str | None]) -> Endpoints:
        deadline = time.monotonic() + self._ready_within
        output: list[str] = []
        ports = _Ports()
        while True:
            try:
                line = lines.get(timeout=max(0.0, deadline - time.monotonic()))
            except queue.Empty:
                message = (
                    f"it did not say it was ready within {self._ready_within} s; "
                    f"its output so far:\n{_joined(output)}"
                )
                raise NodeStartError(message) from None
            if line is None:
                status = process.wait(self._stop_within)
                message = (
                    f"it exited with status {status} before it said it was ready; "
                    f"its output:\n{_joined(output)}"
                )
                raise NodeStartError(message)
            output.append(line.rstrip("\n"))
            if ports.note(line):
                break
        if ports.data is None or ports.control is None:
            message = (
                "it said it was ready without naming the ports it bound for the listener "
                f"`{DATA_LISTENER}` and the control port; its output:\n{_joined(output)}"
            )
            raise NodeStartError(message)
        return Endpoints(LOOPBACK, ports.data, ports.control)


def _joined(output: list[str]) -> str:
    return "\n".join(output)
