package io.github.naharoo.ostrel.sdk;

import java.time.Duration;
import java.util.Optional;

/**
 * How a call ended without a response: an error its op declares, or an outcome that is not a
 * success. Unchecked, so that a stub's {@code call} declares nothing; what to do about it is in
 * {@link #code()} and {@link #executed()}.
 */
public final class CallException extends RuntimeException {
  private static final long serialVersionUID = 1L;

  private final transient Failure failure;
  private final transient DeclaredError error;
  private final transient Optional<CallId> callId;

  CallException(Failure failure, Optional<CallId> callId) {
    super(failure.message(), null, false, false);
    this.failure = failure;
    this.error = null;
    this.callId = callId;
  }

  CallException(DeclaredError error, Optional<CallId> callId) {
    super(Failure.declared(error).message(), null, false, false);
    this.failure = Failure.declared(error);
    this.error = error;
    this.callId = callId;
  }

  /**
   * The error the op declares, if that is how the call ended.
   *
   * @param decoder the stub's decoder of the op's errors
   * @param <E> the errors the op declares
   * @return the error, or nothing when the call ended otherwise
   */
  public <E extends DeclaredReply> Optional<E> declared(ErrorDecoder<E> decoder) {
    if (error == null) {
      return Optional.empty();
    }
    try {
      return decoder.decode(error.typeName(), error.payload());
    } catch (com.google.protobuf.InvalidProtocolBufferException unreadable) {
      return Optional.empty();
    }
  }

  /**
   * The id of the call, which another process can attach to, if Ostrel accepted it.
   *
   * @return the id
   */
  public Optional<CallId> callId() {
    return callId;
  }

  /**
   * What the call ended with.
   *
   * @return the outcome code
   */
  public OutcomeCode code() {
    return failure.code();
  }

  /**
   * Whether the op's handler ran, which decides whether the call may be made again.
   *
   * @return the execution
   */
  public Executed executed() {
    return failure.executed();
  }

  /**
   * Why a {@code REJECTED} call was refused.
   *
   * @return the reason, unspecified for any other outcome
   */
  public RejectReason rejectReason() {
    return failure.rejectReason();
  }

  /**
   * What the gateway or the SDK said of the end.
   *
   * @return the detail, possibly empty
   */
  public String detail() {
    return failure.detail();
  }

  /**
   * The stable name of what happened, such as {@code INVALID_RESPONSE}.
   *
   * @return the code, possibly empty
   */
  public String detailCode() {
    return failure.detailCode();
  }

  /**
   * How many attempts the gateway made.
   *
   * @return the attempts
   */
  public int attempts() {
    return failure.attempts();
  }

  /**
   * How long a throttled caller should wait.
   *
   * @return the wait, if the gateway gave one
   */
  public Optional<Duration> retryAfter() {
    return failure.retryAfter();
  }

  /**
   * Whether the responder marked a declared error worth another attempt.
   *
   * @return true only for a declared error the responder marked so
   */
  public boolean isRetryable() {
    return error != null && error.retryable();
  }

  Failure failure() {
    return failure;
  }
}
