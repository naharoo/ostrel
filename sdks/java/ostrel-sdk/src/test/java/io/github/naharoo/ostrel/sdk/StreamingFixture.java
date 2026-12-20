package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.Accepted;
import io.github.naharoo.ostrel.sdk.wire.CancelCall;
import io.github.naharoo.ostrel.sdk.wire.Credits;
import io.github.naharoo.ostrel.sdk.wire.HalfClose;
import io.github.naharoo.ostrel.sdk.wire.InvokeClientFrame;
import io.github.naharoo.ostrel.sdk.wire.Item;
import java.time.Duration;
import java.time.Instant;

/** A client of a scripted node that opens streaming calls, with the clock a test moves by hand. */
final class StreamingFixture {
  static final Instant WALL = Instant.parse("2026-12-19T10:00:00Z");
  static final String OP = "acme.orders.v1.Feed/Sync";

  final ManualTime clock = ManualTime.startingAt(WALL);
  final ScriptedRpcs rpcs = new ScriptedRpcs();
  final NumberedTokens tokens = new NumberedTokens();
  final Calls calls =
      new Calls(
          new Gateway(
              rpcs,
              NumberedTokens.over(tokens, clock),
              Backoff.drawnBy(window -> window),
              clock.time(),
              Bounds.defaults()));

  static Moment at(long seconds) {
    return Moment.afterStart(Duration.ofSeconds(seconds));
  }

  /**
   * What Accepted carries for a call whose caller may send {@code items} items of {@code bytes}.
   */
  static Accepted.Builder grant(int items, long bytes) {
    return Frames.acceptedBody().setUpCredits(items).setUpCreditBytes(bytes);
  }

  /** The stream of a node that accepted the call and granted what is given. */
  static ScriptedConversation accepting(int items, long bytes) {
    return ScriptedConversation.open().push(Frames.accepted(grant(items, bytes)));
  }

  /** Scripts the next streaming invoke to be answered with the stream, on connection 1. */
  void willOpen(ScriptedConversation script) {
    rpcs.willInvokeStreaming(ScriptedRpcs.answered(script.conversation(new Generation(1)), 1));
  }

  static CallRequest opening() {
    return CallRequest.opening(OP, CallOptions.none());
  }

  static CallRequest withItem(String item) {
    return CallRequest.of(OP, item.getBytes(java.nio.charset.StandardCharsets.UTF_8));
  }

  /** The call opened on {@code script}, started as a call of {@code pattern}. */
  StreamingCall open(
      StreamingCall.Pattern pattern, ScriptedConversation script, CallRequest request) {
    willOpen(script);
    Either<StreamingCall.Opened, Failure> opened = calls.openStreaming(request);
    return StreamingCall.start(
        ((Either.Left<StreamingCall.Opened, Failure>) opened).value(), pattern);
  }

  static InvokeClientFrame item(long seq, String payload) {
    return InvokeClientFrame.newBuilder()
        .setItem(
            Item.newBuilder()
                .setSeq(seq)
                .setPayload(com.google.protobuf.ByteString.copyFromUtf8(payload)))
        .build();
  }

  static InvokeClientFrame credits(int items, long bytes) {
    return InvokeClientFrame.newBuilder()
        .setCredits(Credits.newBuilder().setItems(items).setBytes(bytes))
        .build();
  }

  static InvokeClientFrame halfClose(long seq) {
    return InvokeClientFrame.newBuilder().setHalfClose(HalfClose.newBuilder().setSeq(seq)).build();
  }

  static InvokeClientFrame cancel(String reason) {
    return InvokeClientFrame.newBuilder()
        .setCancel(CancelCall.newBuilder().setReason(reason))
        .build();
  }
}
