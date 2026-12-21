"""The Python consumer of the harness: the stubs of `contract/` written by the generator of the release, called and
served through the installed `ostrel` package.

`describe <file>` writes the descriptor set of the contract; `respond` and `call` take `--endpoint <url>
--client-id <id> --secret <secret>`, `respond` also `--group <name>`, `call` also `--text`, `--numbers`
(comma separated) and `--blob-hex`.
"""

import asyncio
import signal
import sys

from consumer.words.v1 import words_ostrel as words
from consumer.words.v1 import words_pb2 as pb
from google.protobuf import descriptor_pb2

import ostrel

CALL_TIMEOUT = 60.0
DRAIN_TIMEOUT = 3.0


def say(line):
    print(line, flush=True)


def run_name():
    descriptors = descriptor_pb2.FileDescriptorSet.FromString(words.DESCRIPTOR_SET)
    run = next(enum for file in descriptors.file for enum in file.enum_type if enum.name == "Run")
    return run.value[0].name


def flags(arguments):
    read = {}
    pending = iter(arguments)
    for flag in pending:
        if not flag.startswith("--"):
            raise SystemExit(f"`{flag}` is not a flag")
        value = next(pending, None)
        if value is None:
            raise SystemExit(f"`{flag}` needs a value")
        read[flag[2:]] = value
    return read


def flag(read, name):
    if name not in read:
        raise SystemExit(f"`--{name}` is missing")
    return read[name]


async def connected(read):
    config = ostrel.Config.new(
        ostrel.Endpoint.parse(flag(read, "endpoint")),
        ostrel.ClientSecretCredentials(
            ostrel.ClientId.parse(flag(read, "client-id")),
            ostrel.ClientSecret(flag(read, "secret")),
        ),
    )
    return await ostrel.Ostrel.connect(config)


class Reverser(words.WordsHandler):
    async def reverse(self, ctx, request):
        say(f"handled {request.text}")
        return pb.ReverseReply(
            reversed=request.text[::-1],
            sum=sum(request.numbers),
            blob_reversed=request.blob[::-1],
            answered_by=ostrel.SDK_NAME,
        )


async def announce(ready):
    try:
        await ready.wait()
    except Exception as not_ready:
        say(f"not ready: {not_ready}")
    else:
        say("ready")


async def respond(read):
    loop = asyncio.get_running_loop()
    stopping = loop.create_future()
    loop.add_signal_handler(signal.SIGTERM, lambda: stopping.done() or stopping.set_result(None))
    async with await connected(read) as client:
        serving = (
            client.serve(words.words_handlers(Reverser()))
            .only([words.Words.REVERSE])
            .group(flag(read, "group"))
            .capacity(4)
            .drain_timeout(DRAIN_TIMEOUT)
        )
        announcing = asyncio.ensure_future(announce(serving.ready()))
        try:
            await serving.run_until(stopping)
        finally:
            await announcing


async def call(read):
    async with await connected(read) as client:
        answered = await words.WordsClient(client).reverse(
            pb.ReverseRequest(
                text=flag(read, "text"),
                numbers=[int(number) for number in flag(read, "numbers").split(",")],
                blob=bytes.fromhex(flag(read, "blob-hex")),
            ),
            timeout=CALL_TIMEOUT,
        )
    say(
        f"reply reversed={answered.reversed} sum={answered.sum} blob={answered.blob_reversed.hex()} "
        f"by={answered.answered_by} run={run_name()}"
    )


def main(arguments):
    if not arguments:
        raise SystemExit("a command: describe, respond or call")
    command, rest = arguments[0], arguments[1:]
    if command == "describe":
        if len(rest) != 1:
            raise SystemExit("describe needs the file to write")
        with open(rest[0], "wb") as written:
            written.write(words.DESCRIPTOR_SET)
    elif command == "respond":
        asyncio.run(respond(flags(rest)))
    elif command == "call":
        asyncio.run(call(flags(rest)))
    else:
        raise SystemExit(f"`{command}` is not a command of the consumer")


if __name__ == "__main__":
    main(sys.argv[1:])
