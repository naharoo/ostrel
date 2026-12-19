"""The Python SDK of Ostrel."""

from ostrel._version import SDK_NAME, SDK_VERSION
from ostrel.runtime_range import IncompatibleRuntimeError, require_runtime

__all__ = ["SDK_NAME", "SDK_VERSION", "IncompatibleRuntimeError", "require_runtime"]
