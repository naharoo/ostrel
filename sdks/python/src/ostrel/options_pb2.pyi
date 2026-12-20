from google.protobuf import descriptor_pb2 as _descriptor_pb2
from google.protobuf.internal import containers as _containers
from google.protobuf.internal import enum_type_wrapper as _enum_type_wrapper
from google.protobuf import descriptor as _descriptor
from google.protobuf import message as _message
from typing import ClassVar as _ClassVar, Iterable as _Iterable, Mapping as _Mapping, Optional as _Optional, Union as _Union

DESCRIPTOR: _descriptor.FileDescriptor

class Dispatch(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    DISPATCH_UNSPECIFIED: _ClassVar[Dispatch]
    UNICAST: _ClassVar[Dispatch]
    BROADCAST: _ClassVar[Dispatch]

class Delivery(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    DELIVERY_UNSPECIFIED: _ClassVar[Delivery]
    AT_MOST_ONCE: _ClassVar[Delivery]
    AT_LEAST_ONCE: _ClassVar[Delivery]

class JsonUnknownFields(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    JSON_UNKNOWN_FIELDS_UNSPECIFIED: _ClassVar[JsonUnknownFields]
    REJECT: _ClassVar[JsonUnknownFields]
    IGNORE: _ClassVar[JsonUnknownFields]

class Jitter(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    JITTER_UNSPECIFIED: _ClassVar[Jitter]
    NONE: _ClassVar[Jitter]
    FULL: _ClassVar[Jitter]
    EQUAL: _ClassVar[Jitter]

class RetryOn(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    RETRY_ON_UNSPECIFIED: _ClassVar[RetryOn]
    NO_RESPONDERS: _ClassVar[RetryOn]
    THROTTLED: _ClassVar[RetryOn]
    OVERLOADED: _ClassVar[RetryOn]
    APP_ERROR_RETRYABLE: _ClassVar[RetryOn]
    UNAVAILABLE: _ClassVar[RetryOn]
    RESPONDER_LOST: _ClassVar[RetryOn]
    RESPONDER_FAILED: _ClassVar[RetryOn]
    ATTEMPT_TIMEOUT: _ClassVar[RetryOn]
DISPATCH_UNSPECIFIED: Dispatch
UNICAST: Dispatch
BROADCAST: Dispatch
DELIVERY_UNSPECIFIED: Delivery
AT_MOST_ONCE: Delivery
AT_LEAST_ONCE: Delivery
JSON_UNKNOWN_FIELDS_UNSPECIFIED: JsonUnknownFields
REJECT: JsonUnknownFields
IGNORE: JsonUnknownFields
JITTER_UNSPECIFIED: Jitter
NONE: Jitter
FULL: Jitter
EQUAL: Jitter
RETRY_ON_UNSPECIFIED: RetryOn
NO_RESPONDERS: RetryOn
THROTTLED: RetryOn
OVERLOADED: RetryOn
APP_ERROR_RETRYABLE: RetryOn
UNAVAILABLE: RetryOn
RESPONDER_LOST: RetryOn
RESPONDER_FAILED: RetryOn
ATTEMPT_TIMEOUT: RetryOn
OP_FIELD_NUMBER: _ClassVar[int]
op: _descriptor.FieldDescriptor
SERVICE_DEFAULTS_FIELD_NUMBER: _ClassVar[int]
service_defaults: _descriptor.FieldDescriptor

class OpOptions(_message.Message):
    __slots__ = ("dispatch", "delivery", "timeout", "attempt_timeout", "wait_for_responder", "idempotency", "retry", "max_redeliveries", "errors", "authz", "expose", "group_selection", "collect", "stream", "progress_interval", "quotas", "max_request_bytes", "max_response_bytes", "group_max_in_flight", "result_retention", "encrypt_payloads", "inspectable", "log_payloads", "json_unknown_fields", "forward_token")
    DISPATCH_FIELD_NUMBER: _ClassVar[int]
    DELIVERY_FIELD_NUMBER: _ClassVar[int]
    TIMEOUT_FIELD_NUMBER: _ClassVar[int]
    ATTEMPT_TIMEOUT_FIELD_NUMBER: _ClassVar[int]
    WAIT_FOR_RESPONDER_FIELD_NUMBER: _ClassVar[int]
    IDEMPOTENCY_FIELD_NUMBER: _ClassVar[int]
    RETRY_FIELD_NUMBER: _ClassVar[int]
    MAX_REDELIVERIES_FIELD_NUMBER: _ClassVar[int]
    ERRORS_FIELD_NUMBER: _ClassVar[int]
    AUTHZ_FIELD_NUMBER: _ClassVar[int]
    EXPOSE_FIELD_NUMBER: _ClassVar[int]
    GROUP_SELECTION_FIELD_NUMBER: _ClassVar[int]
    COLLECT_FIELD_NUMBER: _ClassVar[int]
    STREAM_FIELD_NUMBER: _ClassVar[int]
    PROGRESS_INTERVAL_FIELD_NUMBER: _ClassVar[int]
    QUOTAS_FIELD_NUMBER: _ClassVar[int]
    MAX_REQUEST_BYTES_FIELD_NUMBER: _ClassVar[int]
    MAX_RESPONSE_BYTES_FIELD_NUMBER: _ClassVar[int]
    GROUP_MAX_IN_FLIGHT_FIELD_NUMBER: _ClassVar[int]
    RESULT_RETENTION_FIELD_NUMBER: _ClassVar[int]
    ENCRYPT_PAYLOADS_FIELD_NUMBER: _ClassVar[int]
    INSPECTABLE_FIELD_NUMBER: _ClassVar[int]
    LOG_PAYLOADS_FIELD_NUMBER: _ClassVar[int]
    JSON_UNKNOWN_FIELDS_FIELD_NUMBER: _ClassVar[int]
    FORWARD_TOKEN_FIELD_NUMBER: _ClassVar[int]
    dispatch: Dispatch
    delivery: Delivery
    timeout: str
    attempt_timeout: str
    wait_for_responder: str
    idempotency: Idempotency
    retry: Retry
    max_redeliveries: int
    errors: _containers.RepeatedScalarFieldContainer[str]
    authz: Authz
    expose: _containers.RepeatedScalarFieldContainer[str]
    group_selection: GroupSelection
    collect: Collect
    stream: StreamOptions
    progress_interval: str
    quotas: _containers.RepeatedCompositeFieldContainer[Quota]
    max_request_bytes: int
    max_response_bytes: int
    group_max_in_flight: int
    result_retention: str
    encrypt_payloads: bool
    inspectable: bool
    log_payloads: bool
    json_unknown_fields: JsonUnknownFields
    forward_token: bool
    def __init__(self, dispatch: _Optional[_Union[Dispatch, str]] = ..., delivery: _Optional[_Union[Delivery, str]] = ..., timeout: _Optional[str] = ..., attempt_timeout: _Optional[str] = ..., wait_for_responder: _Optional[str] = ..., idempotency: _Optional[_Union[Idempotency, _Mapping]] = ..., retry: _Optional[_Union[Retry, _Mapping]] = ..., max_redeliveries: _Optional[int] = ..., errors: _Optional[_Iterable[str]] = ..., authz: _Optional[_Union[Authz, _Mapping]] = ..., expose: _Optional[_Iterable[str]] = ..., group_selection: _Optional[_Union[GroupSelection, _Mapping]] = ..., collect: _Optional[_Union[Collect, _Mapping]] = ..., stream: _Optional[_Union[StreamOptions, _Mapping]] = ..., progress_interval: _Optional[str] = ..., quotas: _Optional[_Iterable[_Union[Quota, _Mapping]]] = ..., max_request_bytes: _Optional[int] = ..., max_response_bytes: _Optional[int] = ..., group_max_in_flight: _Optional[int] = ..., result_retention: _Optional[str] = ..., encrypt_payloads: bool = ..., inspectable: bool = ..., log_payloads: bool = ..., json_unknown_fields: _Optional[_Union[JsonUnknownFields, str]] = ..., forward_token: bool = ...) -> None: ...

class Idempotency(_message.Message):
    __slots__ = ("key_field", "key_header", "window", "scope", "max_cached_result_bytes")
    KEY_FIELD_FIELD_NUMBER: _ClassVar[int]
    KEY_HEADER_FIELD_NUMBER: _ClassVar[int]
    WINDOW_FIELD_NUMBER: _ClassVar[int]
    SCOPE_FIELD_NUMBER: _ClassVar[int]
    MAX_CACHED_RESULT_BYTES_FIELD_NUMBER: _ClassVar[int]
    key_field: str
    key_header: bool
    window: str
    scope: str
    max_cached_result_bytes: int
    def __init__(self, key_field: _Optional[str] = ..., key_header: bool = ..., window: _Optional[str] = ..., scope: _Optional[str] = ..., max_cached_result_bytes: _Optional[int] = ...) -> None: ...

class Retry(_message.Message):
    __slots__ = ("max_attempts", "backoff", "retry_on", "prefer_different_responder")
    MAX_ATTEMPTS_FIELD_NUMBER: _ClassVar[int]
    BACKOFF_FIELD_NUMBER: _ClassVar[int]
    RETRY_ON_FIELD_NUMBER: _ClassVar[int]
    PREFER_DIFFERENT_RESPONDER_FIELD_NUMBER: _ClassVar[int]
    max_attempts: int
    backoff: Backoff
    retry_on: _containers.RepeatedScalarFieldContainer[RetryOn]
    prefer_different_responder: bool
    def __init__(self, max_attempts: _Optional[int] = ..., backoff: _Optional[_Union[Backoff, _Mapping]] = ..., retry_on: _Optional[_Iterable[_Union[RetryOn, str]]] = ..., prefer_different_responder: bool = ...) -> None: ...

class Backoff(_message.Message):
    __slots__ = ("initial", "multiplier", "max", "jitter")
    INITIAL_FIELD_NUMBER: _ClassVar[int]
    MULTIPLIER_FIELD_NUMBER: _ClassVar[int]
    MAX_FIELD_NUMBER: _ClassVar[int]
    JITTER_FIELD_NUMBER: _ClassVar[int]
    initial: str
    multiplier: float
    max: str
    jitter: Jitter
    def __init__(self, initial: _Optional[str] = ..., multiplier: _Optional[float] = ..., max: _Optional[str] = ..., jitter: _Optional[_Union[Jitter, str]] = ...) -> None: ...

class Authz(_message.Message):
    __slots__ = ("call", "serve", "cancel")
    CALL_FIELD_NUMBER: _ClassVar[int]
    SERVE_FIELD_NUMBER: _ClassVar[int]
    CANCEL_FIELD_NUMBER: _ClassVar[int]
    call: str
    serve: str
    cancel: str
    def __init__(self, call: _Optional[str] = ..., serve: _Optional[str] = ..., cancel: _Optional[str] = ...) -> None: ...

class GroupSelection(_message.Message):
    __slots__ = ("mode", "preferred", "target", "prefer_instance_labels", "prefer_instance_wait")
    class Mode(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
        __slots__ = ()
        MODE_UNSPECIFIED: _ClassVar[GroupSelection.Mode]
        ANY: _ClassVar[GroupSelection.Mode]
        PREFERRED: _ClassVar[GroupSelection.Mode]
        TARGETED: _ClassVar[GroupSelection.Mode]
    MODE_UNSPECIFIED: GroupSelection.Mode
    ANY: GroupSelection.Mode
    PREFERRED: GroupSelection.Mode
    TARGETED: GroupSelection.Mode
    class PreferInstanceLabelsEntry(_message.Message):
        __slots__ = ("key", "value")
        KEY_FIELD_NUMBER: _ClassVar[int]
        VALUE_FIELD_NUMBER: _ClassVar[int]
        key: str
        value: str
        def __init__(self, key: _Optional[str] = ..., value: _Optional[str] = ...) -> None: ...
    MODE_FIELD_NUMBER: _ClassVar[int]
    PREFERRED_FIELD_NUMBER: _ClassVar[int]
    TARGET_FIELD_NUMBER: _ClassVar[int]
    PREFER_INSTANCE_LABELS_FIELD_NUMBER: _ClassVar[int]
    PREFER_INSTANCE_WAIT_FIELD_NUMBER: _ClassVar[int]
    mode: GroupSelection.Mode
    preferred: _containers.RepeatedScalarFieldContainer[str]
    target: str
    prefer_instance_labels: _containers.ScalarMap[str, str]
    prefer_instance_wait: str
    def __init__(self, mode: _Optional[_Union[GroupSelection.Mode, str]] = ..., preferred: _Optional[_Iterable[str]] = ..., target: _Optional[str] = ..., prefer_instance_labels: _Optional[_Mapping[str, str]] = ..., prefer_instance_wait: _Optional[str] = ...) -> None: ...

class Collect(_message.Message):
    __slots__ = ("policy", "quorum")
    class Policy(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
        __slots__ = ()
        POLICY_UNSPECIFIED: _ClassVar[Collect.Policy]
        ALL: _ClassVar[Collect.Policy]
        FIRST_OK: _ClassVar[Collect.Policy]
        QUORUM: _ClassVar[Collect.Policy]
    POLICY_UNSPECIFIED: Collect.Policy
    ALL: Collect.Policy
    FIRST_OK: Collect.Policy
    QUORUM: Collect.Policy
    POLICY_FIELD_NUMBER: _ClassVar[int]
    QUORUM_FIELD_NUMBER: _ClassVar[int]
    policy: Collect.Policy
    quorum: int
    def __init__(self, policy: _Optional[_Union[Collect.Policy, str]] = ..., quorum: _Optional[int] = ...) -> None: ...

class StreamOptions(_message.Message):
    __slots__ = ("window_items", "window_bytes", "max_item_bytes", "max_items", "idle_timeout", "validate_items")
    WINDOW_ITEMS_FIELD_NUMBER: _ClassVar[int]
    WINDOW_BYTES_FIELD_NUMBER: _ClassVar[int]
    MAX_ITEM_BYTES_FIELD_NUMBER: _ClassVar[int]
    MAX_ITEMS_FIELD_NUMBER: _ClassVar[int]
    IDLE_TIMEOUT_FIELD_NUMBER: _ClassVar[int]
    VALIDATE_ITEMS_FIELD_NUMBER: _ClassVar[int]
    window_items: int
    window_bytes: int
    max_item_bytes: int
    max_items: int
    idle_timeout: str
    validate_items: bool
    def __init__(self, window_items: _Optional[int] = ..., window_bytes: _Optional[int] = ..., max_item_bytes: _Optional[int] = ..., max_items: _Optional[int] = ..., idle_timeout: _Optional[str] = ..., validate_items: bool = ...) -> None: ...

class Quota(_message.Message):
    __slots__ = ("name", "kind", "key", "rate_per_second", "burst", "max_in_flight", "mode")
    class Kind(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
        __slots__ = ()
        KIND_UNSPECIFIED: _ClassVar[Quota.Kind]
        RATE: _ClassVar[Quota.Kind]
        CONCURRENCY: _ClassVar[Quota.Kind]
    KIND_UNSPECIFIED: Quota.Kind
    RATE: Quota.Kind
    CONCURRENCY: Quota.Kind
    class Mode(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
        __slots__ = ()
        MODE_UNSPECIFIED: _ClassVar[Quota.Mode]
        EXACT: _ClassVar[Quota.Mode]
        LOCAL: _ClassVar[Quota.Mode]
    MODE_UNSPECIFIED: Quota.Mode
    EXACT: Quota.Mode
    LOCAL: Quota.Mode
    NAME_FIELD_NUMBER: _ClassVar[int]
    KIND_FIELD_NUMBER: _ClassVar[int]
    KEY_FIELD_NUMBER: _ClassVar[int]
    RATE_PER_SECOND_FIELD_NUMBER: _ClassVar[int]
    BURST_FIELD_NUMBER: _ClassVar[int]
    MAX_IN_FLIGHT_FIELD_NUMBER: _ClassVar[int]
    MODE_FIELD_NUMBER: _ClassVar[int]
    name: str
    kind: Quota.Kind
    key: str
    rate_per_second: float
    burst: int
    max_in_flight: int
    mode: Quota.Mode
    def __init__(self, name: _Optional[str] = ..., kind: _Optional[_Union[Quota.Kind, str]] = ..., key: _Optional[str] = ..., rate_per_second: _Optional[float] = ..., burst: _Optional[int] = ..., max_in_flight: _Optional[int] = ..., mode: _Optional[_Union[Quota.Mode, str]] = ...) -> None: ...
