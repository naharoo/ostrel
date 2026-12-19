package io.github.naharoo.ostrel.sdk;

import java.util.Optional;

/**
 * What the SDK stood in for: the final frame the gateway never sent, or the call or result it could
 * not pass on. Each message says its own level, and the cause follows it.
 */
sealed interface Interruption {
  /** This level of the chain. */
  String own();

  /** The level below, if there is one. */
  default Optional<String> cause() {
    return Optional.empty();
  }

  /** Every level of the chain as one line. */
  default String message() {
    return cause().map(cause -> own() + ": " + cause).orElse(own());
  }

  /** The stream broke before Ostrel accepted the call, which may have admitted it already. */
  record BeforeAccepted(StreamBroken broken) implements Interruption {
    @Override
    public String own() {
      return broken instanceof StreamBroken.NeverWritten
          ? "the request never reached a node, so the call cannot have run"
          : "the call's stream broke before Ostrel accepted the call, which may have admitted it already";
    }

    @Override
    public Optional<String> cause() {
      return Optional.of(broken.message());
    }
  }

  /** The SDK could not re-attach to the accepted call. */
  record Reattach(StreamBroken broken) implements Interruption {
    @Override
    public String own() {
      return "the sdk could not re-attach to the accepted call";
    }

    @Override
    public Optional<String> cause() {
      return Optional.of(broken.message());
    }
  }

  /**
   * The stream of a streaming call broke after Ostrel accepted it. A stream is never re-attached or
   * submitted again, so the call is over and what the handler did stays unknown.
   */
  record StreamLost(StreamBroken broken) implements Interruption {
    @Override
    public String own() {
      return "the call's stream broke, and a streaming call is never recovered";
    }

    @Override
    public Optional<String> cause() {
      return Optional.of(broken.message());
    }
  }

  /** The deadline passed while the SDK was re-attaching. */
  record DeadlinePassed() implements Interruption {
    @Override
    public String own() {
      return "the call's deadline passed while the sdk was re-attaching to it";
    }
  }

  /** The gateway broke the call protocol. */
  record Protocol(ProtocolViolation violation) implements Interruption {
    @Override
    public String own() {
      return "the gateway broke the call protocol";
    }

    @Override
    public Optional<String> cause() {
      return Optional.of(violation.message());
    }
  }

  /** The caller has no token to write the call with, so it never ran. */
  record Unauthenticated(TokenException token) implements Interruption {
    @Override
    public String own() {
      return "the caller has no access token";
    }

    @Override
    public Optional<String> cause() {
      return Optional.of(token.getMessage());
    }
  }

  /** The caller has no token to attach with, so what the accepted call did stays unknown. */
  record AttachUnauthenticated(TokenException token) implements Interruption {
    @Override
    public String own() {
      return "the sdk could not attach to the accepted call: the caller has no access token";
    }

    @Override
    public Optional<String> cause() {
      return Optional.of(token.getMessage());
    }
  }

  /** The SDK refused the request before it sent anything. */
  record InvalidRequest(String detail) implements Interruption {
    @Override
    public String own() {
      return "the sdk refused the request before sending it: " + detail;
    }
  }

  /** The result the responder sent cannot be decoded. */
  record UnreadableResponse(String reason, Executed executed) implements Interruption {
    @Override
    public String own() {
      return "the result the responder sent cannot be read: " + reason;
    }
  }

  /** The responder reported an error the op does not declare. */
  record UndeclaredError(String typeName, Executed executed) implements Interruption {
    @Override
    public String own() {
      return "the responder reported `" + typeName + "`, which the op does not declare";
    }
  }
}
