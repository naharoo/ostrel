"""The contract a descriptor set holds, and the request that pushes it."""

from __future__ import annotations

import base64
import json

from google.protobuf import descriptor_pb2
from google.protobuf.message import DecodeError


class DescriptorSetError(Exception):
    """A descriptor set that holds no contract the kit can push."""


class MalformedDescriptorSetError(DescriptorSetError):
    def __init__(self, error: DecodeError) -> None:
        super().__init__(f"the descriptor set cannot be read: {error}")


class NoServiceError(DescriptorSetError):
    def __init__(self) -> None:
        super().__init__("the descriptor set declares no service, so it holds no contract to push")


class AmbiguousPackageError(DescriptorSetError):
    def __init__(self, packages: list[str]) -> None:
        named = [f"`{package}`" for package in packages]
        super().__init__(
            f"the descriptor set declares services in {_count(len(packages))} packages, "
            f"{', '.join(named[:-1])} and {named[-1]}; push one contract at a time or name "
            "the package"
        )
        self.packages = packages


def _count(number: int) -> str:
    return {2: "two", 3: "three"}.get(number, str(number))


def contract_package(descriptor_set: bytes) -> str:
    """The package of the contract: the one the files that declare a service share."""
    parsed = descriptor_pb2.FileDescriptorSet()
    try:
        parsed.ParseFromString(descriptor_set)
    except DecodeError as error:
        raise MalformedDescriptorSetError(error) from error
    packages = sorted({file.package for file in parsed.file if file.service})
    if not packages:
        raise NoServiceError
    if len(packages) > 1:
        raise AmbiguousPackageError(packages)
    return packages[0]


def push_request_body(descriptor_set: bytes, package: str, *, force: bool) -> bytes:
    """The JSON body the control port takes to push `package`."""
    return json.dumps(
        {
            "package": package,
            "descriptor_set": base64.b64encode(descriptor_set).decode("ascii"),
            "force": force,
        }
    ).encode("utf-8")
