package io.github.naharoo.ostrel.sdk;

import java.time.Duration;

/** Why a Session stopped carrying frames, with nothing wrong in what it carried. */
sealed interface Break {
  /** The node ended the Session with a status. */
  record Rpc(RpcCode code, String message) implements Break {}

  /** The node closed the Session. */
  record Closed() implements Break {}

  /** The node sent no frame for the lease ttl. */
  record Silent(Duration withoutAFrame) implements Break {}

  /** The node answered the Session and sent no Welcome. */
  record NoWelcome(Duration bound) implements Break {}

  /** The node sent no Registered for some registration within the lease ttl. */
  record NoRegistered(String groups, Duration leaseTtl) implements Break {}

  /** The node no longer holds a registration. */
  record RegistrationLost() implements Break {}

  /** What the break says, for the log of the responder that reconnects. */
  default String describe() {
    return switch (this) {
      case Rpc rpc -> "the node ended the session " + rpc.code() + ": " + rpc.message();
      case Closed closed -> "the node closed the session";
      case Silent silent ->
          "the node sent no frame for " + seconds(silent.withoutAFrame()) + ", so it is gone";
      case NoWelcome none ->
          "the node answered the Session and sent no Welcome within " + seconds(none.bound());
      case NoRegistered none ->
          "the node sent no Registered for "
              + none.groups()
              + " within the lease ttl of "
              + seconds(none.leaseTtl());
      case RegistrationLost lost -> "the node no longer holds the registration";
    };
  }

  private static String seconds(Duration span) {
    return span.toNanosPart() == 0 ? span.toSeconds() + "s" : span.toMillis() + "ms";
  }
}
