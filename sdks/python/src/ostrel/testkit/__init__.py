"""The test kit of the Python SDK: a node of the released image, started for a test."""

from ostrel import SDK_NAME


def sdk_name() -> str:
    """Return the name the SDK under test sends to the node."""
    return SDK_NAME
