"""The test kit of the Python SDK: a node of the released image, started for a test."""

from ostrel._version import SDK_NAME
from ostrel.testkit._availability import skip_reason
from ostrel.testkit._container import (
    ContainerStarter,
    RunningContainer,
    docker_reachable,
    log_strategy,
)
from ostrel.testkit._contract import (
    AmbiguousPackageError,
    DescriptorSetError,
    MalformedDescriptorSetError,
    NoServiceError,
    contract_package,
    push_request_body,
)
from ostrel.testkit._control import (
    ControlError,
    ControlPort,
    ControlUnreachableError,
    HttpAnswer,
    Pushed,
    PushRejectedError,
    http_post,
)
from ostrel.testkit._node import (
    DEFAULT_CLIENT_ID,
    NodeUnavailableError,
    OstrelNode,
    Starters,
    start_node,
)
from ostrel.testkit._process import BinaryStarter, RunningBinary, spawn_process
from ostrel.testkit._source import (
    OSTREL_BIN,
    OSTREL_IMAGE,
    RELEASED_IMAGE,
    EmptySourceError,
    NodeSource,
    SourceKind,
    node_source,
)
from ostrel.testkit._starting import (
    BinaryNotRunnableError,
    ContainerStartError,
    Endpoints,
    ExitedBeforeReadyError,
    NodeStarter,
    NodeStartError,
    NotReadyInTimeError,
    PortsNotNamedError,
    RunningNode,
)


def sdk_name() -> str:
    """Return the name the SDK under test sends to the node."""
    return SDK_NAME


__all__ = [
    "DEFAULT_CLIENT_ID",
    "OSTREL_BIN",
    "OSTREL_IMAGE",
    "RELEASED_IMAGE",
    "AmbiguousPackageError",
    "BinaryNotRunnableError",
    "BinaryStarter",
    "ContainerStartError",
    "ContainerStarter",
    "ControlError",
    "ControlPort",
    "ControlUnreachableError",
    "DescriptorSetError",
    "EmptySourceError",
    "Endpoints",
    "ExitedBeforeReadyError",
    "HttpAnswer",
    "MalformedDescriptorSetError",
    "NoServiceError",
    "NodeSource",
    "NodeStartError",
    "NodeStarter",
    "NodeUnavailableError",
    "NotReadyInTimeError",
    "OstrelNode",
    "PortsNotNamedError",
    "PushRejectedError",
    "Pushed",
    "RunningBinary",
    "RunningContainer",
    "RunningNode",
    "SourceKind",
    "Starters",
    "contract_package",
    "docker_reachable",
    "http_post",
    "log_strategy",
    "node_source",
    "push_request_body",
    "sdk_name",
    "skip_reason",
    "spawn_process",
    "start_node",
]
