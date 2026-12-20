package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.AppError;
import io.github.naharoo.ostrel.sdk.wire.CancelAck;
import io.github.naharoo.ostrel.sdk.wire.Result;

/**
 * What a responder tells the node about how an attempt ended. The details a responder sends are
 * fixed text of this runtime, never what a handler said: a stack trace or a database error must not
 * reach a caller.
 */
sealed interface Reported {
  record Response(ByteString payload) implements Reported {}

  record Declared(String typeName, ByteString payload, boolean retryable, String message)
      implements Reported {}

  record Stopped() implements Reported {}

  record Failure(Failed failed) implements Reported {}

  static Reported of(Handled handled) {
    return switch (handled) {
      case Handled.Response response -> new Response(response.payload());
      case Handled.Declared declared ->
          new Declared(
              declared.typeName(), declared.payload(), declared.retryable(), declared.message());
      case Handled.Undeclared undeclared -> new Failure(Failed.UNDECLARED);
      case Handled.Stopped stopped -> new Stopped();
    };
  }

  default Result toWire(AttemptKey attempt) {
    Result.Builder result = Result.newBuilder().setRef(attempt.toWire());
    switch (this) {
      case Response response -> result.setPayload(response.payload());
      case Declared declared ->
          result.setAppError(
              AppError.newBuilder()
                  .setType(declared.typeName())
                  .setPayload(declared.payload())
                  .setRetryable(declared.retryable())
                  .setMessage(declared.message()));
      case Stopped stopped -> result.setCancelled(CancelAck.getDefaultInstance());
      case Failure failure ->
          result.setFailure(
              io.github.naharoo.ostrel.sdk.wire.Failure.newBuilder()
                  .setDetail(failure.failed().detail())
                  .setDetailCode(failure.failed().detailCode()));
    }
    return result.build();
  }
}
