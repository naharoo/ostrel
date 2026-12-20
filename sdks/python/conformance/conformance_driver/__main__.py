"""The line protocol: JSON lines in, JSON lines out, every command answered under its own id."""

from __future__ import annotations

import asyncio
import json
import sys
from typing import Any

from conformance_driver.driver import Driver
from conformance_driver.shapes import DriverError
from ostrel import SDK_NAME, SDK_VERSION


async def _serve() -> None:
    loop = asyncio.get_running_loop()
    reader = asyncio.StreamReader(limit=1 << 26)
    await loop.connect_read_pipe(lambda: asyncio.StreamReaderProtocol(reader), sys.stdin)
    driver = Driver()
    out = sys.stdout

    def write(line: dict[str, Any]) -> None:
        out.write(json.dumps(line) + "\n")
        out.flush()

    async def answer(identity: Any, name: str, command: dict[str, Any]) -> None:  # noqa: ANN401
        try:
            write({"id": identity, "ok": await driver.run(name, command)})
        except DriverError as error:
            write({"id": identity, "err": error.payload})
        except Exception as error:
            write({"id": identity, "err": {"kind": "internal", "message": repr(error)}})

    write({"ready": True, "sdk": f"{SDK_NAME}/{SDK_VERSION}"})
    tasks: set[asyncio.Task[None]] = set()
    while line := await reader.readline():
        try:
            command = json.loads(line)
        except ValueError:
            continue
        name = command.get("cmd", "")
        if name == "quit":
            await driver.close()
            write({"id": command.get("id"), "ok": None})
            return
        task = asyncio.create_task(answer(command.get("id"), name, command))
        tasks.add(task)
        task.add_done_callback(tasks.discard)


asyncio.run(_serve())
