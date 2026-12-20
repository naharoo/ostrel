"""Uses the surface the golden stub of the code generator needs, after the stub is imported, against
the installed package. Importing a stub looks up only the names it reads while it loads: its
annotations are deferred, and the names it uses inside a function are looked up when the function
runs. So this resolves every deferred annotation of the stub, builds the handlers of every service,
prepares calls of the ops that have a key field, and builds a configuration, each through the
names the stub and a program take from `ostrel`.

Usage: wheel_proof.py <directory of the generated modules>, with the interpreter of an environment
that holds the wheel and nothing of the source tree. Exits with a message naming what is missing.
"""

from __future__ import annotations

import importlib
import inspect
import re
import sys
import typing
from pathlib import Path
from typing import Any

STUB = "acme.orders.v1.orders_ostrel"
PORT = 50051
AVAILABLE = 2
SERVICES = ("orders", "quotes", "ledger", "notices", "feed")


class MissingError(Exception):
    """What the installed package lacks, or does differently from what the stub needs."""


def require(condition: object, message: str) -> None:
    if not condition:
        raise MissingError(message)


def installed_package() -> Any:  # noqa: ANN401
    import ostrel  # noqa: PLC0415

    require(
        "site-packages" in ostrel.__file__, f"ostrel is not the installed one: {ostrel.__file__}"
    )
    leaked = [entry for entry in sys.path if entry.endswith(("sdks/python/src", "sdks/python"))]
    require(not leaked, f"the source tree is on sys.path: {leaked}")
    return ostrel


def names_the_stub_reads(path: Path) -> set[str]:
    return set(re.findall(r"_sdk\.([A-Za-z_]+)", path.read_text(encoding="utf-8")))


def message_of(function: Any, error: Exception) -> str:  # noqa: ANN401
    return f"{function.__qualname__} names what the installed ostrel lacks: {error}"


def resolve_annotations(stub: Any) -> int:  # noqa: ANN401
    """Every deferred annotation of a function or method of the stub, resolved."""
    resolved = 0
    functions: list[Any] = []
    for value in vars(stub).values():
        if inspect.isfunction(value):
            functions.append(value)
        elif inspect.isclass(value) and value.__module__ == stub.__name__:
            functions.extend(m for m in vars(value).values() if inspect.isfunction(m))
    for function in functions:
        try:
            typing.get_type_hints(function, vars(stub))
        except (NameError, AttributeError) as error:
            message = f"{function.__qualname__} names what the installed ostrel lacks: {error}"
            raise MissingError(message) from error
        resolved += 1
    return resolved


def build_handlers(stub: Any, ostrel: Any) -> int:  # noqa: ANN401
    built = 0
    for service in SERVICES:
        handler = getattr(stub, f"{service.capitalize()}Handler")
        methods = sorted(handler.__abstractmethods__)

        async def nothing(*_arguments: object) -> None:
            return None

        implementation = type("Implementation", (handler,), dict.fromkeys(methods, nothing))
        handlers = getattr(stub, f"{service}_handlers")(implementation())
        require(isinstance(handlers, ostrel.Handlers), f"{service}_handlers is not Handlers")
        require(len(list(handlers.ops())) == len(methods), f"{service}_handlers lacks an entry")
        built += len(methods)
    return built


def prepare_keyed_calls(stub: Any, ostrel: Any) -> int:  # noqa: ANN401
    from ostrel.call import prepare  # noqa: PLC0415

    messages = stub._pb0
    accepted = {
        "_orders_create_op": messages.CreateOrderRequest(order_id="o-1"),
        "_orders_reserve_op": messages.ReserveRequest(reservation_id="r-1"),
        "_ledger_count_op": messages.Tally(sequence=0),
        "_ledger_settle_op": messages.Receipt(step=messages.Step()),
        "_ledger_close_op": messages.Batch(
            entry=messages.Entry(counter=messages.Counter(sequence=0))
        ),
    }
    for name, request in accepted.items():
        op = getattr(stub, name)
        refused = type(request)()
        try:
            prepare(op, refused, {}, 0.0)
        except ostrel.CallFailed as failure:
            require(
                failure.code is ostrel.OutcomeCode.REJECTED
                and failure.executed is ostrel.Executed.NO,
                f"{name} refused an empty key as {failure.code}, executed {failure.executed}",
            )
        else:
            message = f"{name} took a request whose key field is empty"
            raise MissingError(message) from None
        call = prepare(op, request, {}, 0.0)
        require(call.op == op.id, f"{name} prepared the call of another op")
    return len(accepted)


def build_configuration(ostrel: Any) -> None:  # noqa: ANN401
    credentials = ostrel.ClientSecretCredentials(
        ostrel.ClientId.parse("billing"), ostrel.ClientSecret("secret")
    )
    config = ostrel.Config.new(ostrel.Endpoint.parse("http://127.0.0.1:50051"), credentials)
    require(config.endpoint.port == PORT, "the configuration lost its endpoint")
    require(ostrel.Ostrel.connect, "there is no ostrel.Ostrel.connect")
    synchronous = importlib.import_module("ostrel.sync")
    require(
        hasattr(synchronous, "Ostrel") and hasattr(synchronous, "InsideEventLoopError"),
        "no ostrel.sync",
    )


def declared_error(stub: Any, ostrel: Any) -> None:  # noqa: ANN401
    error = stub.OrdersCreateInsufficientStock(
        stub._pb0.InsufficientStock(sku="s", available=AVAILABLE)
    )
    require(isinstance(error, ostrel.DeclaredError), "a declared error is no DeclaredError")
    require(error.payload.available == AVAILABLE, "a declared error lost its payload")


def main(generated: str) -> None:
    sys.path.insert(0, generated)
    ostrel = installed_package()
    stub = importlib.import_module(STUB)
    stub_path = Path(generated, *STUB.split(".")).with_suffix(".py")
    absent = sorted(names_the_stub_reads(stub_path) - set(ostrel.__all__))
    require(not absent, f"the stub reads names ostrel does not export: {', '.join(absent)}")
    annotations = resolve_annotations(stub)
    handlers = build_handlers(stub, ostrel)
    keyed = prepare_keyed_calls(stub, ostrel)
    declared_error(stub, ostrel)
    build_configuration(ostrel)
    sys.stdout.write(
        f"wheel: the golden stub's surface is used after the import: {annotations} annotated "
        f"callables resolved, {handlers} handlers built, {keyed} keyed calls prepared, "
        f"ostrel from {Path(ostrel.__file__).parent}\n"
    )


if __name__ == "__main__":
    try:
        main(sys.argv[1])
    except MissingError as error:
        sys.stderr.write(f"wheel proof FAILED: {error}\n")
        raise SystemExit(1) from error
