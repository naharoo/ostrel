package io.github.naharoo.ostrel.sdk;

import java.util.Optional;

/** The cancel of a streaming call, which every stream handle offers. */
final class Cancels {
  private Cancels() {}

  static CallSnapshot of(StreamingCall call, String reason) {
    try {
      return call.cancel(reason);
    } catch (RpcFailed failed) {
      throw new CallException(Failure.interrupted(failed.onAttach()), Optional.of(call.callId()));
    }
  }
}
