package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.AppError;
import io.github.naharoo.ostrel.sdk.wire.Final;
import io.github.naharoo.ostrel.sdk.wire.Outcome;
import java.util.Optional;

/** How a request-response call ended. */
sealed interface Completion {
  /** The op's response, as the responder encoded it. */
  final class Response implements Completion {
    private final byte[] payload;

    Response(byte[] payload) {
      this.payload = payload;
    }

    byte[] payload() {
      return payload.clone();
    }
  }

  /** An error the op declares. */
  record Declared(DeclaredError error) implements Completion {}

  /** The call ended with no response. */
  record Failed(Failure failure) implements Completion {}

  /** What the {@code Final} frame of a call stream says the call ended with. */
  static Completion ofFinal(Final frame) {
    if (!frame.hasOutcome()) {
      return violated(ProtocolViolation.finalWithoutOutcome());
    }
    Outcome outcome = frame.getOutcome();
    Optional<OutcomeCode> code = OutcomeCode.fromWire(outcome.getCodeValue());
    if (code.isEmpty()) {
      return violated(ProtocolViolation.outcomeUnreadable());
    }
    return switch (code.get()) {
      case OK -> new Response(frame.getPayload().toByteArray());
      case APP_ERROR -> {
        if (!outcome.hasAppError()) {
          yield violated(ProtocolViolation.appErrorWithoutError());
        }
        AppError error = outcome.getAppError();
        yield new Declared(
            new DeclaredError(
                error.getType(),
                error.getPayload().toByteArray(),
                error.getRetryable(),
                error.getMessage(),
                Executed.fromWire(outcome.getExecutedValue())));
      }
      default -> new Failed(Failure.ofOutcome(code.get(), outcome));
    };
  }

  /** The completion of a call that the SDK stood in for the gateway to end. */
  static Completion failed(Interruption interruption) {
    return new Failed(Failure.interrupted(interruption));
  }

  private static Completion violated(ProtocolViolation violation) {
    return new Failed(Failure.interrupted(new Interruption.Protocol(violation)));
  }
}
