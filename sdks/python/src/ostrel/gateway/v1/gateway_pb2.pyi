from google.protobuf import duration_pb2 as _duration_pb2
from google.protobuf import timestamp_pb2 as _timestamp_pb2
from google.protobuf.internal import containers as _containers
from google.protobuf.internal import enum_type_wrapper as _enum_type_wrapper
from google.protobuf import descriptor as _descriptor
from google.protobuf import message as _message
from typing import ClassVar as _ClassVar, Iterable as _Iterable, Mapping as _Mapping, Optional as _Optional, Union as _Union

DESCRIPTOR: _descriptor.FileDescriptor

class ExchangePattern(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    EXCHANGE_PATTERN_UNSPECIFIED: _ClassVar[ExchangePattern]
    REQUEST_RESPONSE: _ClassVar[ExchangePattern]
    REQUEST_STREAM: _ClassVar[ExchangePattern]
    STREAM_REQUEST: _ClassVar[ExchangePattern]
    CHANNEL: _ClassVar[ExchangePattern]

class OutcomeCode(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    OUTCOME_CODE_UNSPECIFIED: _ClassVar[OutcomeCode]
    OK: _ClassVar[OutcomeCode]
    APP_ERROR: _ClassVar[OutcomeCode]
    REJECTED: _ClassVar[OutcomeCode]
    THROTTLED: _ClassVar[OutcomeCode]
    OVERLOADED: _ClassVar[OutcomeCode]
    NO_RESPONDERS: _ClassVar[OutcomeCode]
    UNAVAILABLE: _ClassVar[OutcomeCode]
    RESPONDER_LOST: _ClassVar[OutcomeCode]
    RESPONDER_FAILED: _ClassVar[OutcomeCode]
    DEADLINE_EXCEEDED: _ClassVar[OutcomeCode]
    CANCELLED: _ClassVar[OutcomeCode]
    STREAM_INTERRUPTED: _ClassVar[OutcomeCode]
    INCOMPLETE: _ClassVar[OutcomeCode]
    IDEMPOTENCY_CONFLICT: _ClassVar[OutcomeCode]
    RESULT_EXPIRED: _ClassVar[OutcomeCode]
    INTERNAL: _ClassVar[OutcomeCode]

class Executed(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    EXECUTED_UNSPECIFIED: _ClassVar[Executed]
    NO: _ClassVar[Executed]
    YES: _ClassVar[Executed]
    UNKNOWN: _ClassVar[Executed]

class RejectReason(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    REJECT_REASON_UNSPECIFIED: _ClassVar[RejectReason]
    UNAUTHENTICATED: _ClassVar[RejectReason]
    PERMISSION_DENIED: _ClassVar[RejectReason]
    INVALID_ARGUMENT: _ClassVar[RejectReason]
    NOT_FOUND: _ClassVar[RejectReason]
    PAYLOAD_TOO_LARGE: _ClassVar[RejectReason]
    UNSUPPORTED: _ClassVar[RejectReason]
    POLICY_INVALID: _ClassVar[RejectReason]
    INCOMPATIBLE_CONTRACT: _ClassVar[RejectReason]
    SDK_UNSUPPORTED: _ClassVar[RejectReason]

class CallState(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    CALL_STATE_UNSPECIFIED: _ClassVar[CallState]
    ADMITTED: _ClassVar[CallState]
    WAITING: _ClassVar[CallState]
    QUEUED: _ClassVar[CallState]
    RUNNING: _ClassVar[CallState]
    BACKOFF: _ClassVar[CallState]
    COMPLETED: _ClassVar[CallState]

class SdkStatus(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
    __slots__ = ()
    SDK_STATUS_UNSPECIFIED: _ClassVar[SdkStatus]
    SUPPORTED: _ClassVar[SdkStatus]
    DEPRECATED: _ClassVar[SdkStatus]
EXCHANGE_PATTERN_UNSPECIFIED: ExchangePattern
REQUEST_RESPONSE: ExchangePattern
REQUEST_STREAM: ExchangePattern
STREAM_REQUEST: ExchangePattern
CHANNEL: ExchangePattern
OUTCOME_CODE_UNSPECIFIED: OutcomeCode
OK: OutcomeCode
APP_ERROR: OutcomeCode
REJECTED: OutcomeCode
THROTTLED: OutcomeCode
OVERLOADED: OutcomeCode
NO_RESPONDERS: OutcomeCode
UNAVAILABLE: OutcomeCode
RESPONDER_LOST: OutcomeCode
RESPONDER_FAILED: OutcomeCode
DEADLINE_EXCEEDED: OutcomeCode
CANCELLED: OutcomeCode
STREAM_INTERRUPTED: OutcomeCode
INCOMPLETE: OutcomeCode
IDEMPOTENCY_CONFLICT: OutcomeCode
RESULT_EXPIRED: OutcomeCode
INTERNAL: OutcomeCode
EXECUTED_UNSPECIFIED: Executed
NO: Executed
YES: Executed
UNKNOWN: Executed
REJECT_REASON_UNSPECIFIED: RejectReason
UNAUTHENTICATED: RejectReason
PERMISSION_DENIED: RejectReason
INVALID_ARGUMENT: RejectReason
NOT_FOUND: RejectReason
PAYLOAD_TOO_LARGE: RejectReason
UNSUPPORTED: RejectReason
POLICY_INVALID: RejectReason
INCOMPATIBLE_CONTRACT: RejectReason
SDK_UNSUPPORTED: RejectReason
CALL_STATE_UNSPECIFIED: CallState
ADMITTED: CallState
WAITING: CallState
QUEUED: CallState
RUNNING: CallState
BACKOFF: CallState
COMPLETED: CallState
SDK_STATUS_UNSPECIFIED: SdkStatus
SUPPORTED: SdkStatus
DEPRECATED: SdkStatus

class AppError(_message.Message):
    __slots__ = ("type", "payload", "retryable", "message")
    TYPE_FIELD_NUMBER: _ClassVar[int]
    PAYLOAD_FIELD_NUMBER: _ClassVar[int]
    RETRYABLE_FIELD_NUMBER: _ClassVar[int]
    MESSAGE_FIELD_NUMBER: _ClassVar[int]
    type: str
    payload: bytes
    retryable: bool
    message: str
    def __init__(self, type: _Optional[str] = ..., payload: _Optional[bytes] = ..., retryable: bool = ..., message: _Optional[str] = ...) -> None: ...

class Outcome(_message.Message):
    __slots__ = ("code", "executed", "reject_reason", "app_error", "detail", "detail_code", "attempts", "retry_after", "call_id", "quota_limit")
    CODE_FIELD_NUMBER: _ClassVar[int]
    EXECUTED_FIELD_NUMBER: _ClassVar[int]
    REJECT_REASON_FIELD_NUMBER: _ClassVar[int]
    APP_ERROR_FIELD_NUMBER: _ClassVar[int]
    DETAIL_FIELD_NUMBER: _ClassVar[int]
    DETAIL_CODE_FIELD_NUMBER: _ClassVar[int]
    ATTEMPTS_FIELD_NUMBER: _ClassVar[int]
    RETRY_AFTER_FIELD_NUMBER: _ClassVar[int]
    CALL_ID_FIELD_NUMBER: _ClassVar[int]
    QUOTA_LIMIT_FIELD_NUMBER: _ClassVar[int]
    code: OutcomeCode
    executed: Executed
    reject_reason: RejectReason
    app_error: AppError
    detail: str
    detail_code: str
    attempts: int
    retry_after: _duration_pb2.Duration
    call_id: str
    quota_limit: QuotaLimit
    def __init__(self, code: _Optional[_Union[OutcomeCode, str]] = ..., executed: _Optional[_Union[Executed, str]] = ..., reject_reason: _Optional[_Union[RejectReason, str]] = ..., app_error: _Optional[_Union[AppError, _Mapping]] = ..., detail: _Optional[str] = ..., detail_code: _Optional[str] = ..., attempts: _Optional[int] = ..., retry_after: _Optional[_Union[_duration_pb2.Duration, _Mapping]] = ..., call_id: _Optional[str] = ..., quota_limit: _Optional[_Union[QuotaLimit, _Mapping]] = ...) -> None: ...

class QuotaLimit(_message.Message):
    __slots__ = ("quota", "limit", "window")
    QUOTA_FIELD_NUMBER: _ClassVar[int]
    LIMIT_FIELD_NUMBER: _ClassVar[int]
    WINDOW_FIELD_NUMBER: _ClassVar[int]
    quota: str
    limit: int
    window: _duration_pb2.Duration
    def __init__(self, quota: _Optional[str] = ..., limit: _Optional[int] = ..., window: _Optional[_Union[_duration_pb2.Duration, _Mapping]] = ...) -> None: ...

class TraceContext(_message.Message):
    __slots__ = ("traceparent", "tracestate", "baggage")
    TRACEPARENT_FIELD_NUMBER: _ClassVar[int]
    TRACESTATE_FIELD_NUMBER: _ClassVar[int]
    BAGGAGE_FIELD_NUMBER: _ClassVar[int]
    traceparent: str
    tracestate: str
    baggage: str
    def __init__(self, traceparent: _Optional[str] = ..., tracestate: _Optional[str] = ..., baggage: _Optional[str] = ...) -> None: ...

class Item(_message.Message):
    __slots__ = ("seq", "payload")
    SEQ_FIELD_NUMBER: _ClassVar[int]
    PAYLOAD_FIELD_NUMBER: _ClassVar[int]
    seq: int
    payload: bytes
    def __init__(self, seq: _Optional[int] = ..., payload: _Optional[bytes] = ...) -> None: ...

class Credits(_message.Message):
    __slots__ = ("items", "bytes")
    ITEMS_FIELD_NUMBER: _ClassVar[int]
    BYTES_FIELD_NUMBER: _ClassVar[int]
    items: int
    bytes: int
    def __init__(self, items: _Optional[int] = ..., bytes: _Optional[int] = ...) -> None: ...

class Progress(_message.Message):
    __slots__ = ("percent", "message", "at")
    PERCENT_FIELD_NUMBER: _ClassVar[int]
    MESSAGE_FIELD_NUMBER: _ClassVar[int]
    AT_FIELD_NUMBER: _ClassVar[int]
    percent: int
    message: str
    at: _timestamp_pb2.Timestamp
    def __init__(self, percent: _Optional[int] = ..., message: _Optional[str] = ..., at: _Optional[_Union[_timestamp_pb2.Timestamp, _Mapping]] = ...) -> None: ...

class BranchResult(_message.Message):
    __slots__ = ("group", "outcome", "payload")
    GROUP_FIELD_NUMBER: _ClassVar[int]
    OUTCOME_FIELD_NUMBER: _ClassVar[int]
    PAYLOAD_FIELD_NUMBER: _ClassVar[int]
    group: str
    outcome: Outcome
    payload: bytes
    def __init__(self, group: _Optional[str] = ..., outcome: _Optional[_Union[Outcome, _Mapping]] = ..., payload: _Optional[bytes] = ...) -> None: ...

class InvokeClientFrame(_message.Message):
    __slots__ = ("header", "item", "credits", "half_close", "cancel", "detach")
    HEADER_FIELD_NUMBER: _ClassVar[int]
    ITEM_FIELD_NUMBER: _ClassVar[int]
    CREDITS_FIELD_NUMBER: _ClassVar[int]
    HALF_CLOSE_FIELD_NUMBER: _ClassVar[int]
    CANCEL_FIELD_NUMBER: _ClassVar[int]
    DETACH_FIELD_NUMBER: _ClassVar[int]
    header: CallHeader
    item: Item
    credits: Credits
    half_close: HalfClose
    cancel: CancelCall
    detach: Detach
    def __init__(self, header: _Optional[_Union[CallHeader, _Mapping]] = ..., item: _Optional[_Union[Item, _Mapping]] = ..., credits: _Optional[_Union[Credits, _Mapping]] = ..., half_close: _Optional[_Union[HalfClose, _Mapping]] = ..., cancel: _Optional[_Union[CancelCall, _Mapping]] = ..., detach: _Optional[_Union[Detach, _Mapping]] = ...) -> None: ...

class CallHeader(_message.Message):
    __slots__ = ("op", "payload", "on_behalf_of", "idempotency_key", "timeout", "wait_for_responder", "max_attempts", "target_group", "metadata", "trace", "initial_credits", "descriptor_hash", "client_request_id", "type_name", "initial_credit_bytes")
    class MetadataEntry(_message.Message):
        __slots__ = ("key", "value")
        KEY_FIELD_NUMBER: _ClassVar[int]
        VALUE_FIELD_NUMBER: _ClassVar[int]
        key: str
        value: str
        def __init__(self, key: _Optional[str] = ..., value: _Optional[str] = ...) -> None: ...
    OP_FIELD_NUMBER: _ClassVar[int]
    PAYLOAD_FIELD_NUMBER: _ClassVar[int]
    ON_BEHALF_OF_FIELD_NUMBER: _ClassVar[int]
    IDEMPOTENCY_KEY_FIELD_NUMBER: _ClassVar[int]
    TIMEOUT_FIELD_NUMBER: _ClassVar[int]
    WAIT_FOR_RESPONDER_FIELD_NUMBER: _ClassVar[int]
    MAX_ATTEMPTS_FIELD_NUMBER: _ClassVar[int]
    TARGET_GROUP_FIELD_NUMBER: _ClassVar[int]
    METADATA_FIELD_NUMBER: _ClassVar[int]
    TRACE_FIELD_NUMBER: _ClassVar[int]
    INITIAL_CREDITS_FIELD_NUMBER: _ClassVar[int]
    DESCRIPTOR_HASH_FIELD_NUMBER: _ClassVar[int]
    CLIENT_REQUEST_ID_FIELD_NUMBER: _ClassVar[int]
    TYPE_NAME_FIELD_NUMBER: _ClassVar[int]
    INITIAL_CREDIT_BYTES_FIELD_NUMBER: _ClassVar[int]
    op: str
    payload: bytes
    on_behalf_of: str
    idempotency_key: str
    timeout: _duration_pb2.Duration
    wait_for_responder: _duration_pb2.Duration
    max_attempts: int
    target_group: str
    metadata: _containers.ScalarMap[str, str]
    trace: TraceContext
    initial_credits: int
    descriptor_hash: str
    client_request_id: str
    type_name: str
    initial_credit_bytes: int
    def __init__(self, op: _Optional[str] = ..., payload: _Optional[bytes] = ..., on_behalf_of: _Optional[str] = ..., idempotency_key: _Optional[str] = ..., timeout: _Optional[_Union[_duration_pb2.Duration, _Mapping]] = ..., wait_for_responder: _Optional[_Union[_duration_pb2.Duration, _Mapping]] = ..., max_attempts: _Optional[int] = ..., target_group: _Optional[str] = ..., metadata: _Optional[_Mapping[str, str]] = ..., trace: _Optional[_Union[TraceContext, _Mapping]] = ..., initial_credits: _Optional[int] = ..., descriptor_hash: _Optional[str] = ..., client_request_id: _Optional[str] = ..., type_name: _Optional[str] = ..., initial_credit_bytes: _Optional[int] = ...) -> None: ...

class HalfClose(_message.Message):
    __slots__ = ("seq",)
    SEQ_FIELD_NUMBER: _ClassVar[int]
    seq: int
    def __init__(self, seq: _Optional[int] = ...) -> None: ...

class CancelCall(_message.Message):
    __slots__ = ("reason",)
    REASON_FIELD_NUMBER: _ClassVar[int]
    reason: str
    def __init__(self, reason: _Optional[str] = ...) -> None: ...

class Detach(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class InvokeServerFrame(_message.Message):
    __slots__ = ("accepted", "item", "credits", "progress", "branch", "final", "moved", "keepalive")
    ACCEPTED_FIELD_NUMBER: _ClassVar[int]
    ITEM_FIELD_NUMBER: _ClassVar[int]
    CREDITS_FIELD_NUMBER: _ClassVar[int]
    PROGRESS_FIELD_NUMBER: _ClassVar[int]
    BRANCH_FIELD_NUMBER: _ClassVar[int]
    FINAL_FIELD_NUMBER: _ClassVar[int]
    MOVED_FIELD_NUMBER: _ClassVar[int]
    KEEPALIVE_FIELD_NUMBER: _ClassVar[int]
    accepted: Accepted
    item: Item
    credits: Credits
    progress: Progress
    branch: BranchResult
    final: Final
    moved: Moved
    keepalive: Keepalive
    def __init__(self, accepted: _Optional[_Union[Accepted, _Mapping]] = ..., item: _Optional[_Union[Item, _Mapping]] = ..., credits: _Optional[_Union[Credits, _Mapping]] = ..., progress: _Optional[_Union[Progress, _Mapping]] = ..., branch: _Optional[_Union[BranchResult, _Mapping]] = ..., final: _Optional[_Union[Final, _Mapping]] = ..., moved: _Optional[_Union[Moved, _Mapping]] = ..., keepalive: _Optional[_Union[Keepalive, _Mapping]] = ...) -> None: ...

class Keepalive(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class Accepted(_message.Message):
    __slots__ = ("call_id", "attached", "deprecated", "revision", "deadline", "effective_timeout", "effective_max_attempts", "effective_wait_for_responder", "keepalive_interval", "up_credits", "up_credit_bytes")
    CALL_ID_FIELD_NUMBER: _ClassVar[int]
    ATTACHED_FIELD_NUMBER: _ClassVar[int]
    DEPRECATED_FIELD_NUMBER: _ClassVar[int]
    REVISION_FIELD_NUMBER: _ClassVar[int]
    DEADLINE_FIELD_NUMBER: _ClassVar[int]
    EFFECTIVE_TIMEOUT_FIELD_NUMBER: _ClassVar[int]
    EFFECTIVE_MAX_ATTEMPTS_FIELD_NUMBER: _ClassVar[int]
    EFFECTIVE_WAIT_FOR_RESPONDER_FIELD_NUMBER: _ClassVar[int]
    KEEPALIVE_INTERVAL_FIELD_NUMBER: _ClassVar[int]
    UP_CREDITS_FIELD_NUMBER: _ClassVar[int]
    UP_CREDIT_BYTES_FIELD_NUMBER: _ClassVar[int]
    call_id: str
    attached: bool
    deprecated: bool
    revision: int
    deadline: _timestamp_pb2.Timestamp
    effective_timeout: _duration_pb2.Duration
    effective_max_attempts: int
    effective_wait_for_responder: _duration_pb2.Duration
    keepalive_interval: _duration_pb2.Duration
    up_credits: int
    up_credit_bytes: int
    def __init__(self, call_id: _Optional[str] = ..., attached: bool = ..., deprecated: bool = ..., revision: _Optional[int] = ..., deadline: _Optional[_Union[_timestamp_pb2.Timestamp, _Mapping]] = ..., effective_timeout: _Optional[_Union[_duration_pb2.Duration, _Mapping]] = ..., effective_max_attempts: _Optional[int] = ..., effective_wait_for_responder: _Optional[_Union[_duration_pb2.Duration, _Mapping]] = ..., keepalive_interval: _Optional[_Union[_duration_pb2.Duration, _Mapping]] = ..., up_credits: _Optional[int] = ..., up_credit_bytes: _Optional[int] = ...) -> None: ...

class Final(_message.Message):
    __slots__ = ("outcome", "payload", "branches")
    OUTCOME_FIELD_NUMBER: _ClassVar[int]
    PAYLOAD_FIELD_NUMBER: _ClassVar[int]
    BRANCHES_FIELD_NUMBER: _ClassVar[int]
    outcome: Outcome
    payload: bytes
    branches: _containers.RepeatedCompositeFieldContainer[BranchResult]
    def __init__(self, outcome: _Optional[_Union[Outcome, _Mapping]] = ..., payload: _Optional[bytes] = ..., branches: _Optional[_Iterable[_Union[BranchResult, _Mapping]]] = ...) -> None: ...

class Moved(_message.Message):
    __slots__ = ("reason",)
    REASON_FIELD_NUMBER: _ClassVar[int]
    reason: str
    def __init__(self, reason: _Optional[str] = ...) -> None: ...

class AttachClientFrame(_message.Message):
    __slots__ = ("header", "cancel", "detach")
    HEADER_FIELD_NUMBER: _ClassVar[int]
    CANCEL_FIELD_NUMBER: _ClassVar[int]
    DETACH_FIELD_NUMBER: _ClassVar[int]
    header: AttachHeader
    cancel: CancelCall
    detach: Detach
    def __init__(self, header: _Optional[_Union[AttachHeader, _Mapping]] = ..., cancel: _Optional[_Union[CancelCall, _Mapping]] = ..., detach: _Optional[_Union[Detach, _Mapping]] = ...) -> None: ...

class AttachHeader(_message.Message):
    __slots__ = ("call_id", "timeout", "trace", "on_behalf_of", "expected_op")
    CALL_ID_FIELD_NUMBER: _ClassVar[int]
    TIMEOUT_FIELD_NUMBER: _ClassVar[int]
    TRACE_FIELD_NUMBER: _ClassVar[int]
    ON_BEHALF_OF_FIELD_NUMBER: _ClassVar[int]
    EXPECTED_OP_FIELD_NUMBER: _ClassVar[int]
    call_id: str
    timeout: _duration_pb2.Duration
    trace: TraceContext
    on_behalf_of: str
    expected_op: str
    def __init__(self, call_id: _Optional[str] = ..., timeout: _Optional[_Union[_duration_pb2.Duration, _Mapping]] = ..., trace: _Optional[_Union[TraceContext, _Mapping]] = ..., on_behalf_of: _Optional[str] = ..., expected_op: _Optional[str] = ...) -> None: ...

class CancelRequest(_message.Message):
    __slots__ = ("call_id", "key", "reason", "on_behalf_of")
    CALL_ID_FIELD_NUMBER: _ClassVar[int]
    KEY_FIELD_NUMBER: _ClassVar[int]
    REASON_FIELD_NUMBER: _ClassVar[int]
    ON_BEHALF_OF_FIELD_NUMBER: _ClassVar[int]
    call_id: str
    key: KeySelector
    reason: str
    on_behalf_of: str
    def __init__(self, call_id: _Optional[str] = ..., key: _Optional[_Union[KeySelector, _Mapping]] = ..., reason: _Optional[str] = ..., on_behalf_of: _Optional[str] = ...) -> None: ...

class KeySelector(_message.Message):
    __slots__ = ("op", "idempotency_key")
    OP_FIELD_NUMBER: _ClassVar[int]
    IDEMPOTENCY_KEY_FIELD_NUMBER: _ClassVar[int]
    op: str
    idempotency_key: str
    def __init__(self, op: _Optional[str] = ..., idempotency_key: _Optional[str] = ...) -> None: ...

class CancelResponse(_message.Message):
    __slots__ = ("status",)
    STATUS_FIELD_NUMBER: _ClassVar[int]
    status: CallStatus
    def __init__(self, status: _Optional[_Union[CallStatus, _Mapping]] = ...) -> None: ...

class GetCallRequest(_message.Message):
    __slots__ = ("call_id", "include_result", "on_behalf_of")
    CALL_ID_FIELD_NUMBER: _ClassVar[int]
    INCLUDE_RESULT_FIELD_NUMBER: _ClassVar[int]
    ON_BEHALF_OF_FIELD_NUMBER: _ClassVar[int]
    call_id: str
    include_result: bool
    on_behalf_of: str
    def __init__(self, call_id: _Optional[str] = ..., include_result: bool = ..., on_behalf_of: _Optional[str] = ...) -> None: ...

class CallStatus(_message.Message):
    __slots__ = ("call_id", "op", "state", "cancel_requested", "deadline", "progress", "outcome", "payload", "branches")
    CALL_ID_FIELD_NUMBER: _ClassVar[int]
    OP_FIELD_NUMBER: _ClassVar[int]
    STATE_FIELD_NUMBER: _ClassVar[int]
    CANCEL_REQUESTED_FIELD_NUMBER: _ClassVar[int]
    DEADLINE_FIELD_NUMBER: _ClassVar[int]
    PROGRESS_FIELD_NUMBER: _ClassVar[int]
    OUTCOME_FIELD_NUMBER: _ClassVar[int]
    PAYLOAD_FIELD_NUMBER: _ClassVar[int]
    BRANCHES_FIELD_NUMBER: _ClassVar[int]
    call_id: str
    op: str
    state: CallState
    cancel_requested: bool
    deadline: _timestamp_pb2.Timestamp
    progress: Progress
    outcome: Outcome
    payload: bytes
    branches: _containers.RepeatedCompositeFieldContainer[BranchResult]
    def __init__(self, call_id: _Optional[str] = ..., op: _Optional[str] = ..., state: _Optional[_Union[CallState, str]] = ..., cancel_requested: bool = ..., deadline: _Optional[_Union[_timestamp_pb2.Timestamp, _Mapping]] = ..., progress: _Optional[_Union[Progress, _Mapping]] = ..., outcome: _Optional[_Union[Outcome, _Mapping]] = ..., payload: _Optional[bytes] = ..., branches: _Optional[_Iterable[_Union[BranchResult, _Mapping]]] = ...) -> None: ...

class AttemptRef(_message.Message):
    __slots__ = ("call_id", "branch", "attempt")
    CALL_ID_FIELD_NUMBER: _ClassVar[int]
    BRANCH_FIELD_NUMBER: _ClassVar[int]
    ATTEMPT_FIELD_NUMBER: _ClassVar[int]
    call_id: str
    branch: str
    attempt: int
    def __init__(self, call_id: _Optional[str] = ..., branch: _Optional[str] = ..., attempt: _Optional[int] = ...) -> None: ...

class SessionClientFrame(_message.Message):
    __slots__ = ("hello", "register", "deregister", "grant", "heartbeat", "result", "item", "stream_credits", "half_close", "reauth", "drain")
    HELLO_FIELD_NUMBER: _ClassVar[int]
    REGISTER_FIELD_NUMBER: _ClassVar[int]
    DEREGISTER_FIELD_NUMBER: _ClassVar[int]
    GRANT_FIELD_NUMBER: _ClassVar[int]
    HEARTBEAT_FIELD_NUMBER: _ClassVar[int]
    RESULT_FIELD_NUMBER: _ClassVar[int]
    ITEM_FIELD_NUMBER: _ClassVar[int]
    STREAM_CREDITS_FIELD_NUMBER: _ClassVar[int]
    HALF_CLOSE_FIELD_NUMBER: _ClassVar[int]
    REAUTH_FIELD_NUMBER: _ClassVar[int]
    DRAIN_FIELD_NUMBER: _ClassVar[int]
    hello: Hello
    register: Register
    deregister: Deregister
    grant: GrantInvocations
    heartbeat: Heartbeat
    result: Result
    item: SessionItem
    stream_credits: SessionCredits
    half_close: SessionHalfClose
    reauth: ReAuth
    drain: Drain
    def __init__(self, hello: _Optional[_Union[Hello, _Mapping]] = ..., register: _Optional[_Union[Register, _Mapping]] = ..., deregister: _Optional[_Union[Deregister, _Mapping]] = ..., grant: _Optional[_Union[GrantInvocations, _Mapping]] = ..., heartbeat: _Optional[_Union[Heartbeat, _Mapping]] = ..., result: _Optional[_Union[Result, _Mapping]] = ..., item: _Optional[_Union[SessionItem, _Mapping]] = ..., stream_credits: _Optional[_Union[SessionCredits, _Mapping]] = ..., half_close: _Optional[_Union[SessionHalfClose, _Mapping]] = ..., reauth: _Optional[_Union[ReAuth, _Mapping]] = ..., drain: _Optional[_Union[Drain, _Mapping]] = ...) -> None: ...

class Hello(_message.Message):
    __slots__ = ("sdk", "sdk_version", "protocol", "capabilities", "resume")
    SDK_FIELD_NUMBER: _ClassVar[int]
    SDK_VERSION_FIELD_NUMBER: _ClassVar[int]
    PROTOCOL_FIELD_NUMBER: _ClassVar[int]
    CAPABILITIES_FIELD_NUMBER: _ClassVar[int]
    RESUME_FIELD_NUMBER: _ClassVar[int]
    sdk: str
    sdk_version: str
    protocol: str
    capabilities: _containers.RepeatedScalarFieldContainer[str]
    resume: Resume
    def __init__(self, sdk: _Optional[str] = ..., sdk_version: _Optional[str] = ..., protocol: _Optional[str] = ..., capabilities: _Optional[_Iterable[str]] = ..., resume: _Optional[_Union[Resume, _Mapping]] = ...) -> None: ...

class Resume(_message.Message):
    __slots__ = ("previous_session_id", "registrations", "in_flight")
    PREVIOUS_SESSION_ID_FIELD_NUMBER: _ClassVar[int]
    REGISTRATIONS_FIELD_NUMBER: _ClassVar[int]
    IN_FLIGHT_FIELD_NUMBER: _ClassVar[int]
    previous_session_id: str
    registrations: _containers.RepeatedCompositeFieldContainer[Register]
    in_flight: _containers.RepeatedCompositeFieldContainer[AttemptRef]
    def __init__(self, previous_session_id: _Optional[str] = ..., registrations: _Optional[_Iterable[_Union[Register, _Mapping]]] = ..., in_flight: _Optional[_Iterable[_Union[AttemptRef, _Mapping]]] = ...) -> None: ...

class Register(_message.Message):
    __slots__ = ("reg_ref", "reg_id", "group", "ops", "capacity", "descriptor_set", "descriptor_hash", "labels")
    class LabelsEntry(_message.Message):
        __slots__ = ("key", "value")
        KEY_FIELD_NUMBER: _ClassVar[int]
        VALUE_FIELD_NUMBER: _ClassVar[int]
        key: str
        value: str
        def __init__(self, key: _Optional[str] = ..., value: _Optional[str] = ...) -> None: ...
    REG_REF_FIELD_NUMBER: _ClassVar[int]
    REG_ID_FIELD_NUMBER: _ClassVar[int]
    GROUP_FIELD_NUMBER: _ClassVar[int]
    OPS_FIELD_NUMBER: _ClassVar[int]
    CAPACITY_FIELD_NUMBER: _ClassVar[int]
    DESCRIPTOR_SET_FIELD_NUMBER: _ClassVar[int]
    DESCRIPTOR_HASH_FIELD_NUMBER: _ClassVar[int]
    LABELS_FIELD_NUMBER: _ClassVar[int]
    reg_ref: str
    reg_id: str
    group: str
    ops: _containers.RepeatedScalarFieldContainer[str]
    capacity: int
    descriptor_set: bytes
    descriptor_hash: str
    labels: _containers.ScalarMap[str, str]
    def __init__(self, reg_ref: _Optional[str] = ..., reg_id: _Optional[str] = ..., group: _Optional[str] = ..., ops: _Optional[_Iterable[str]] = ..., capacity: _Optional[int] = ..., descriptor_set: _Optional[bytes] = ..., descriptor_hash: _Optional[str] = ..., labels: _Optional[_Mapping[str, str]] = ...) -> None: ...

class Deregister(_message.Message):
    __slots__ = ("reg_id",)
    REG_ID_FIELD_NUMBER: _ClassVar[int]
    reg_id: str
    def __init__(self, reg_id: _Optional[str] = ...) -> None: ...

class GrantInvocations(_message.Message):
    __slots__ = ("reg_id", "n")
    REG_ID_FIELD_NUMBER: _ClassVar[int]
    N_FIELD_NUMBER: _ClassVar[int]
    reg_id: str
    n: int
    def __init__(self, reg_id: _Optional[str] = ..., n: _Optional[int] = ...) -> None: ...

class Heartbeat(_message.Message):
    __slots__ = ("in_flight",)
    IN_FLIGHT_FIELD_NUMBER: _ClassVar[int]
    in_flight: _containers.RepeatedCompositeFieldContainer[AttemptHeartbeat]
    def __init__(self, in_flight: _Optional[_Iterable[_Union[AttemptHeartbeat, _Mapping]]] = ...) -> None: ...

class AttemptHeartbeat(_message.Message):
    __slots__ = ("ref", "progress")
    REF_FIELD_NUMBER: _ClassVar[int]
    PROGRESS_FIELD_NUMBER: _ClassVar[int]
    ref: AttemptRef
    progress: Progress
    def __init__(self, ref: _Optional[_Union[AttemptRef, _Mapping]] = ..., progress: _Optional[_Union[Progress, _Mapping]] = ...) -> None: ...

class Result(_message.Message):
    __slots__ = ("ref", "payload", "app_error", "failure", "cancelled")
    REF_FIELD_NUMBER: _ClassVar[int]
    PAYLOAD_FIELD_NUMBER: _ClassVar[int]
    APP_ERROR_FIELD_NUMBER: _ClassVar[int]
    FAILURE_FIELD_NUMBER: _ClassVar[int]
    CANCELLED_FIELD_NUMBER: _ClassVar[int]
    ref: AttemptRef
    payload: bytes
    app_error: AppError
    failure: Failure
    cancelled: CancelAck
    def __init__(self, ref: _Optional[_Union[AttemptRef, _Mapping]] = ..., payload: _Optional[bytes] = ..., app_error: _Optional[_Union[AppError, _Mapping]] = ..., failure: _Optional[_Union[Failure, _Mapping]] = ..., cancelled: _Optional[_Union[CancelAck, _Mapping]] = ...) -> None: ...

class Failure(_message.Message):
    __slots__ = ("detail", "detail_code")
    DETAIL_FIELD_NUMBER: _ClassVar[int]
    DETAIL_CODE_FIELD_NUMBER: _ClassVar[int]
    detail: str
    detail_code: str
    def __init__(self, detail: _Optional[str] = ..., detail_code: _Optional[str] = ...) -> None: ...

class CancelAck(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class SessionItem(_message.Message):
    __slots__ = ("ref", "seq", "payload")
    REF_FIELD_NUMBER: _ClassVar[int]
    SEQ_FIELD_NUMBER: _ClassVar[int]
    PAYLOAD_FIELD_NUMBER: _ClassVar[int]
    ref: AttemptRef
    seq: int
    payload: bytes
    def __init__(self, ref: _Optional[_Union[AttemptRef, _Mapping]] = ..., seq: _Optional[int] = ..., payload: _Optional[bytes] = ...) -> None: ...

class SessionCredits(_message.Message):
    __slots__ = ("ref", "items", "bytes")
    REF_FIELD_NUMBER: _ClassVar[int]
    ITEMS_FIELD_NUMBER: _ClassVar[int]
    BYTES_FIELD_NUMBER: _ClassVar[int]
    ref: AttemptRef
    items: int
    bytes: int
    def __init__(self, ref: _Optional[_Union[AttemptRef, _Mapping]] = ..., items: _Optional[int] = ..., bytes: _Optional[int] = ...) -> None: ...

class SessionHalfClose(_message.Message):
    __slots__ = ("ref", "seq")
    REF_FIELD_NUMBER: _ClassVar[int]
    SEQ_FIELD_NUMBER: _ClassVar[int]
    ref: AttemptRef
    seq: int
    def __init__(self, ref: _Optional[_Union[AttemptRef, _Mapping]] = ..., seq: _Optional[int] = ...) -> None: ...

class ReAuth(_message.Message):
    __slots__ = ("access_token",)
    ACCESS_TOKEN_FIELD_NUMBER: _ClassVar[int]
    access_token: str
    def __init__(self, access_token: _Optional[str] = ...) -> None: ...

class Drain(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class Drained(_message.Message):
    __slots__ = ()
    def __init__(self) -> None: ...

class SessionServerFrame(_message.Message):
    __slots__ = ("welcome", "registered", "register_failed", "invocation", "heartbeat_ack", "result_ack", "cancel", "item", "stream_credits", "half_close", "stream_end", "reauth_ok", "go_away", "drained")
    WELCOME_FIELD_NUMBER: _ClassVar[int]
    REGISTERED_FIELD_NUMBER: _ClassVar[int]
    REGISTER_FAILED_FIELD_NUMBER: _ClassVar[int]
    INVOCATION_FIELD_NUMBER: _ClassVar[int]
    HEARTBEAT_ACK_FIELD_NUMBER: _ClassVar[int]
    RESULT_ACK_FIELD_NUMBER: _ClassVar[int]
    CANCEL_FIELD_NUMBER: _ClassVar[int]
    ITEM_FIELD_NUMBER: _ClassVar[int]
    STREAM_CREDITS_FIELD_NUMBER: _ClassVar[int]
    HALF_CLOSE_FIELD_NUMBER: _ClassVar[int]
    STREAM_END_FIELD_NUMBER: _ClassVar[int]
    REAUTH_OK_FIELD_NUMBER: _ClassVar[int]
    GO_AWAY_FIELD_NUMBER: _ClassVar[int]
    DRAINED_FIELD_NUMBER: _ClassVar[int]
    welcome: Welcome
    registered: Registered
    register_failed: RegisterFailed
    invocation: Invocation
    heartbeat_ack: HeartbeatAck
    result_ack: ResultAck
    cancel: CancelInvocation
    item: SessionItem
    stream_credits: SessionCredits
    half_close: SessionHalfClose
    stream_end: StreamEnd
    reauth_ok: ReAuthOk
    go_away: GoAway
    drained: Drained
    def __init__(self, welcome: _Optional[_Union[Welcome, _Mapping]] = ..., registered: _Optional[_Union[Registered, _Mapping]] = ..., register_failed: _Optional[_Union[RegisterFailed, _Mapping]] = ..., invocation: _Optional[_Union[Invocation, _Mapping]] = ..., heartbeat_ack: _Optional[_Union[HeartbeatAck, _Mapping]] = ..., result_ack: _Optional[_Union[ResultAck, _Mapping]] = ..., cancel: _Optional[_Union[CancelInvocation, _Mapping]] = ..., item: _Optional[_Union[SessionItem, _Mapping]] = ..., stream_credits: _Optional[_Union[SessionCredits, _Mapping]] = ..., half_close: _Optional[_Union[SessionHalfClose, _Mapping]] = ..., stream_end: _Optional[_Union[StreamEnd, _Mapping]] = ..., reauth_ok: _Optional[_Union[ReAuthOk, _Mapping]] = ..., go_away: _Optional[_Union[GoAway, _Mapping]] = ..., drained: _Optional[_Union[Drained, _Mapping]] = ...) -> None: ...

class Welcome(_message.Message):
    __slots__ = ("session_id", "node_id", "capabilities", "lease_ttl", "heartbeat_interval", "token_expires_at", "sdk_status", "gone")
    SESSION_ID_FIELD_NUMBER: _ClassVar[int]
    NODE_ID_FIELD_NUMBER: _ClassVar[int]
    CAPABILITIES_FIELD_NUMBER: _ClassVar[int]
    LEASE_TTL_FIELD_NUMBER: _ClassVar[int]
    HEARTBEAT_INTERVAL_FIELD_NUMBER: _ClassVar[int]
    TOKEN_EXPIRES_AT_FIELD_NUMBER: _ClassVar[int]
    SDK_STATUS_FIELD_NUMBER: _ClassVar[int]
    GONE_FIELD_NUMBER: _ClassVar[int]
    session_id: str
    node_id: str
    capabilities: _containers.RepeatedScalarFieldContainer[str]
    lease_ttl: _duration_pb2.Duration
    heartbeat_interval: _duration_pb2.Duration
    token_expires_at: _timestamp_pb2.Timestamp
    sdk_status: SdkStatus
    gone: _containers.RepeatedCompositeFieldContainer[AttemptRef]
    def __init__(self, session_id: _Optional[str] = ..., node_id: _Optional[str] = ..., capabilities: _Optional[_Iterable[str]] = ..., lease_ttl: _Optional[_Union[_duration_pb2.Duration, _Mapping]] = ..., heartbeat_interval: _Optional[_Union[_duration_pb2.Duration, _Mapping]] = ..., token_expires_at: _Optional[_Union[_timestamp_pb2.Timestamp, _Mapping]] = ..., sdk_status: _Optional[_Union[SdkStatus, str]] = ..., gone: _Optional[_Iterable[_Union[AttemptRef, _Mapping]]] = ...) -> None: ...

class Registered(_message.Message):
    __slots__ = ("reg_ref", "reg_id", "lease_expires_at")
    REG_REF_FIELD_NUMBER: _ClassVar[int]
    REG_ID_FIELD_NUMBER: _ClassVar[int]
    LEASE_EXPIRES_AT_FIELD_NUMBER: _ClassVar[int]
    reg_ref: str
    reg_id: str
    lease_expires_at: _timestamp_pb2.Timestamp
    def __init__(self, reg_ref: _Optional[str] = ..., reg_id: _Optional[str] = ..., lease_expires_at: _Optional[_Union[_timestamp_pb2.Timestamp, _Mapping]] = ...) -> None: ...

class RegisterFailed(_message.Message):
    __slots__ = ("reg_ref", "reason", "violations")
    REG_REF_FIELD_NUMBER: _ClassVar[int]
    REASON_FIELD_NUMBER: _ClassVar[int]
    VIOLATIONS_FIELD_NUMBER: _ClassVar[int]
    reg_ref: str
    reason: RejectReason
    violations: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, reg_ref: _Optional[str] = ..., reason: _Optional[_Union[RejectReason, str]] = ..., violations: _Optional[_Iterable[str]] = ...) -> None: ...

class Invocation(_message.Message):
    __slots__ = ("ref", "op", "revision", "exchange_pattern", "deadline", "attempt", "idempotency_key", "payload", "metadata", "trace", "client", "user", "tenant", "forwarded_token", "initial_credits", "lease_expires_at", "declared_errors", "progress_interval", "attempt_deadline", "request_type", "response_type", "stream", "reg_id", "time_left", "initial_credit_bytes")
    class MetadataEntry(_message.Message):
        __slots__ = ("key", "value")
        KEY_FIELD_NUMBER: _ClassVar[int]
        VALUE_FIELD_NUMBER: _ClassVar[int]
        key: str
        value: str
        def __init__(self, key: _Optional[str] = ..., value: _Optional[str] = ...) -> None: ...
    REF_FIELD_NUMBER: _ClassVar[int]
    OP_FIELD_NUMBER: _ClassVar[int]
    REVISION_FIELD_NUMBER: _ClassVar[int]
    EXCHANGE_PATTERN_FIELD_NUMBER: _ClassVar[int]
    DEADLINE_FIELD_NUMBER: _ClassVar[int]
    ATTEMPT_FIELD_NUMBER: _ClassVar[int]
    IDEMPOTENCY_KEY_FIELD_NUMBER: _ClassVar[int]
    PAYLOAD_FIELD_NUMBER: _ClassVar[int]
    METADATA_FIELD_NUMBER: _ClassVar[int]
    TRACE_FIELD_NUMBER: _ClassVar[int]
    CLIENT_FIELD_NUMBER: _ClassVar[int]
    USER_FIELD_NUMBER: _ClassVar[int]
    TENANT_FIELD_NUMBER: _ClassVar[int]
    FORWARDED_TOKEN_FIELD_NUMBER: _ClassVar[int]
    INITIAL_CREDITS_FIELD_NUMBER: _ClassVar[int]
    LEASE_EXPIRES_AT_FIELD_NUMBER: _ClassVar[int]
    DECLARED_ERRORS_FIELD_NUMBER: _ClassVar[int]
    PROGRESS_INTERVAL_FIELD_NUMBER: _ClassVar[int]
    ATTEMPT_DEADLINE_FIELD_NUMBER: _ClassVar[int]
    REQUEST_TYPE_FIELD_NUMBER: _ClassVar[int]
    RESPONSE_TYPE_FIELD_NUMBER: _ClassVar[int]
    STREAM_FIELD_NUMBER: _ClassVar[int]
    REG_ID_FIELD_NUMBER: _ClassVar[int]
    TIME_LEFT_FIELD_NUMBER: _ClassVar[int]
    INITIAL_CREDIT_BYTES_FIELD_NUMBER: _ClassVar[int]
    ref: AttemptRef
    op: str
    revision: int
    exchange_pattern: ExchangePattern
    deadline: _timestamp_pb2.Timestamp
    attempt: int
    idempotency_key: str
    payload: bytes
    metadata: _containers.ScalarMap[str, str]
    trace: TraceContext
    client: Identity
    user: Identity
    tenant: str
    forwarded_token: str
    initial_credits: int
    lease_expires_at: _timestamp_pb2.Timestamp
    declared_errors: _containers.RepeatedScalarFieldContainer[str]
    progress_interval: _duration_pb2.Duration
    attempt_deadline: _timestamp_pb2.Timestamp
    request_type: str
    response_type: str
    stream: StreamLimits
    reg_id: str
    time_left: _duration_pb2.Duration
    initial_credit_bytes: int
    def __init__(self, ref: _Optional[_Union[AttemptRef, _Mapping]] = ..., op: _Optional[str] = ..., revision: _Optional[int] = ..., exchange_pattern: _Optional[_Union[ExchangePattern, str]] = ..., deadline: _Optional[_Union[_timestamp_pb2.Timestamp, _Mapping]] = ..., attempt: _Optional[int] = ..., idempotency_key: _Optional[str] = ..., payload: _Optional[bytes] = ..., metadata: _Optional[_Mapping[str, str]] = ..., trace: _Optional[_Union[TraceContext, _Mapping]] = ..., client: _Optional[_Union[Identity, _Mapping]] = ..., user: _Optional[_Union[Identity, _Mapping]] = ..., tenant: _Optional[str] = ..., forwarded_token: _Optional[str] = ..., initial_credits: _Optional[int] = ..., lease_expires_at: _Optional[_Union[_timestamp_pb2.Timestamp, _Mapping]] = ..., declared_errors: _Optional[_Iterable[str]] = ..., progress_interval: _Optional[_Union[_duration_pb2.Duration, _Mapping]] = ..., attempt_deadline: _Optional[_Union[_timestamp_pb2.Timestamp, _Mapping]] = ..., request_type: _Optional[str] = ..., response_type: _Optional[str] = ..., stream: _Optional[_Union[StreamLimits, _Mapping]] = ..., reg_id: _Optional[str] = ..., time_left: _Optional[_Union[_duration_pb2.Duration, _Mapping]] = ..., initial_credit_bytes: _Optional[int] = ...) -> None: ...

class StreamLimits(_message.Message):
    __slots__ = ("window_items", "window_bytes", "max_item_bytes", "max_items")
    WINDOW_ITEMS_FIELD_NUMBER: _ClassVar[int]
    WINDOW_BYTES_FIELD_NUMBER: _ClassVar[int]
    MAX_ITEM_BYTES_FIELD_NUMBER: _ClassVar[int]
    MAX_ITEMS_FIELD_NUMBER: _ClassVar[int]
    window_items: int
    window_bytes: int
    max_item_bytes: int
    max_items: int
    def __init__(self, window_items: _Optional[int] = ..., window_bytes: _Optional[int] = ..., max_item_bytes: _Optional[int] = ..., max_items: _Optional[int] = ...) -> None: ...

class Identity(_message.Message):
    __slots__ = ("id", "labels", "attributes")
    class LabelsEntry(_message.Message):
        __slots__ = ("key", "value")
        KEY_FIELD_NUMBER: _ClassVar[int]
        VALUE_FIELD_NUMBER: _ClassVar[int]
        key: str
        value: str
        def __init__(self, key: _Optional[str] = ..., value: _Optional[str] = ...) -> None: ...
    class AttributesEntry(_message.Message):
        __slots__ = ("key", "value")
        KEY_FIELD_NUMBER: _ClassVar[int]
        VALUE_FIELD_NUMBER: _ClassVar[int]
        key: str
        value: AttributeValue
        def __init__(self, key: _Optional[str] = ..., value: _Optional[_Union[AttributeValue, _Mapping]] = ...) -> None: ...
    ID_FIELD_NUMBER: _ClassVar[int]
    LABELS_FIELD_NUMBER: _ClassVar[int]
    ATTRIBUTES_FIELD_NUMBER: _ClassVar[int]
    id: str
    labels: _containers.ScalarMap[str, str]
    attributes: _containers.MessageMap[str, AttributeValue]
    def __init__(self, id: _Optional[str] = ..., labels: _Optional[_Mapping[str, str]] = ..., attributes: _Optional[_Mapping[str, AttributeValue]] = ...) -> None: ...

class AttributeValue(_message.Message):
    __slots__ = ("string_value", "bool_value", "int_value", "string_list_value")
    STRING_VALUE_FIELD_NUMBER: _ClassVar[int]
    BOOL_VALUE_FIELD_NUMBER: _ClassVar[int]
    INT_VALUE_FIELD_NUMBER: _ClassVar[int]
    STRING_LIST_VALUE_FIELD_NUMBER: _ClassVar[int]
    string_value: str
    bool_value: bool
    int_value: int
    string_list_value: StringList
    def __init__(self, string_value: _Optional[str] = ..., bool_value: bool = ..., int_value: _Optional[int] = ..., string_list_value: _Optional[_Union[StringList, _Mapping]] = ...) -> None: ...

class StringList(_message.Message):
    __slots__ = ("values",)
    VALUES_FIELD_NUMBER: _ClassVar[int]
    values: _containers.RepeatedScalarFieldContainer[str]
    def __init__(self, values: _Optional[_Iterable[str]] = ...) -> None: ...

class HeartbeatAck(_message.Message):
    __slots__ = ("registrations", "attempts")
    REGISTRATIONS_FIELD_NUMBER: _ClassVar[int]
    ATTEMPTS_FIELD_NUMBER: _ClassVar[int]
    registrations: _containers.RepeatedCompositeFieldContainer[RegState]
    attempts: _containers.RepeatedCompositeFieldContainer[AttemptState]
    def __init__(self, registrations: _Optional[_Iterable[_Union[RegState, _Mapping]]] = ..., attempts: _Optional[_Iterable[_Union[AttemptState, _Mapping]]] = ...) -> None: ...

class RegState(_message.Message):
    __slots__ = ("reg_id", "live", "lease_expires_at")
    REG_ID_FIELD_NUMBER: _ClassVar[int]
    LIVE_FIELD_NUMBER: _ClassVar[int]
    LEASE_EXPIRES_AT_FIELD_NUMBER: _ClassVar[int]
    reg_id: str
    live: bool
    lease_expires_at: _timestamp_pb2.Timestamp
    def __init__(self, reg_id: _Optional[str] = ..., live: bool = ..., lease_expires_at: _Optional[_Union[_timestamp_pb2.Timestamp, _Mapping]] = ...) -> None: ...

class AttemptState(_message.Message):
    __slots__ = ("ref", "state", "cancel_reason")
    class State(int, metaclass=_enum_type_wrapper.EnumTypeWrapper):
        __slots__ = ()
        STATE_UNSPECIFIED: _ClassVar[AttemptState.State]
        RUNNING: _ClassVar[AttemptState.State]
        CANCEL_REQUESTED: _ClassVar[AttemptState.State]
        GONE: _ClassVar[AttemptState.State]
    STATE_UNSPECIFIED: AttemptState.State
    RUNNING: AttemptState.State
    CANCEL_REQUESTED: AttemptState.State
    GONE: AttemptState.State
    REF_FIELD_NUMBER: _ClassVar[int]
    STATE_FIELD_NUMBER: _ClassVar[int]
    CANCEL_REASON_FIELD_NUMBER: _ClassVar[int]
    ref: AttemptRef
    state: AttemptState.State
    cancel_reason: str
    def __init__(self, ref: _Optional[_Union[AttemptRef, _Mapping]] = ..., state: _Optional[_Union[AttemptState.State, str]] = ..., cancel_reason: _Optional[str] = ...) -> None: ...

class ResultAck(_message.Message):
    __slots__ = ("ref", "accepted", "retry")
    REF_FIELD_NUMBER: _ClassVar[int]
    ACCEPTED_FIELD_NUMBER: _ClassVar[int]
    RETRY_FIELD_NUMBER: _ClassVar[int]
    ref: AttemptRef
    accepted: bool
    retry: bool
    def __init__(self, ref: _Optional[_Union[AttemptRef, _Mapping]] = ..., accepted: bool = ..., retry: bool = ...) -> None: ...

class CancelInvocation(_message.Message):
    __slots__ = ("ref", "reason")
    REF_FIELD_NUMBER: _ClassVar[int]
    REASON_FIELD_NUMBER: _ClassVar[int]
    ref: AttemptRef
    reason: str
    def __init__(self, ref: _Optional[_Union[AttemptRef, _Mapping]] = ..., reason: _Optional[str] = ...) -> None: ...

class StreamEnd(_message.Message):
    __slots__ = ("ref", "outcome")
    REF_FIELD_NUMBER: _ClassVar[int]
    OUTCOME_FIELD_NUMBER: _ClassVar[int]
    ref: AttemptRef
    outcome: Outcome
    def __init__(self, ref: _Optional[_Union[AttemptRef, _Mapping]] = ..., outcome: _Optional[_Union[Outcome, _Mapping]] = ...) -> None: ...

class ReAuthOk(_message.Message):
    __slots__ = ("expires_at",)
    EXPIRES_AT_FIELD_NUMBER: _ClassVar[int]
    expires_at: _timestamp_pb2.Timestamp
    def __init__(self, expires_at: _Optional[_Union[_timestamp_pb2.Timestamp, _Mapping]] = ...) -> None: ...

class GoAway(_message.Message):
    __slots__ = ("reason", "reconnect_after")
    REASON_FIELD_NUMBER: _ClassVar[int]
    RECONNECT_AFTER_FIELD_NUMBER: _ClassVar[int]
    reason: str
    reconnect_after: _duration_pb2.Duration
    def __init__(self, reason: _Optional[str] = ..., reconnect_after: _Optional[_Union[_duration_pb2.Duration, _Mapping]] = ...) -> None: ...
