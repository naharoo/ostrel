package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import com.google.protobuf.Timestamp;
import io.github.naharoo.ostrel.sdk.wire.Accepted;
import io.github.naharoo.ostrel.sdk.wire.AppError;
import io.github.naharoo.ostrel.sdk.wire.BranchResult;
import io.github.naharoo.ostrel.sdk.wire.Credits;
import io.github.naharoo.ostrel.sdk.wire.Final;
import io.github.naharoo.ostrel.sdk.wire.InvokeServerFrame;
import io.github.naharoo.ostrel.sdk.wire.Item;
import io.github.naharoo.ostrel.sdk.wire.Keepalive;
import io.github.naharoo.ostrel.sdk.wire.Moved;
import io.github.naharoo.ostrel.sdk.wire.Outcome;
import io.github.naharoo.ostrel.sdk.wire.Progress;
import java.time.Duration;
import java.time.Instant;

/** The server frames of a call stream, as a node writes them. */
final class Frames {
  static final String CALL = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
  static final Instant DEADLINE = Instant.parse("2026-12-19T10:05:00Z");

  private Frames() {}

  static Timestamp timestamp(Instant at) {
    return Timestamp.newBuilder().setSeconds(at.getEpochSecond()).setNanos(at.getNano()).build();
  }

  static com.google.protobuf.Duration duration(Duration span) {
    return com.google.protobuf.Duration.newBuilder()
        .setSeconds(span.getSeconds())
        .setNanos(span.getNano())
        .build();
  }

  static Accepted.Builder acceptedBody() {
    return Accepted.newBuilder().setCallId(CALL).setDeadline(timestamp(DEADLINE));
  }

  static InvokeServerFrame accepted() {
    return InvokeServerFrame.newBuilder().setAccepted(acceptedBody()).build();
  }

  static InvokeServerFrame accepted(Accepted.Builder body) {
    return InvokeServerFrame.newBuilder().setAccepted(body).build();
  }

  static InvokeServerFrame acceptedEvery(Duration keepalive) {
    return accepted(acceptedBody().setKeepaliveInterval(duration(keepalive)));
  }

  static InvokeServerFrame keepalive() {
    return InvokeServerFrame.newBuilder().setKeepalive(Keepalive.getDefaultInstance()).build();
  }

  static InvokeServerFrame progress(int percent, String message) {
    return InvokeServerFrame.newBuilder()
        .setProgress(Progress.newBuilder().setPercent(percent).setMessage(message))
        .build();
  }

  static InvokeServerFrame progressWithoutPercent(String message) {
    return InvokeServerFrame.newBuilder()
        .setProgress(Progress.newBuilder().setMessage(message))
        .build();
  }

  static InvokeServerFrame moved(String reason) {
    return InvokeServerFrame.newBuilder().setMoved(Moved.newBuilder().setReason(reason)).build();
  }

  static InvokeServerFrame item() {
    return InvokeServerFrame.newBuilder().setItem(Item.getDefaultInstance()).build();
  }

  static InvokeServerFrame credits() {
    return InvokeServerFrame.newBuilder().setCredits(Credits.getDefaultInstance()).build();
  }

  static InvokeServerFrame item(long seq, String payload) {
    return InvokeServerFrame.newBuilder()
        .setItem(Item.newBuilder().setSeq(seq).setPayload(ByteString.copyFromUtf8(payload)))
        .build();
  }

  static InvokeServerFrame credits(int items, long bytes) {
    return InvokeServerFrame.newBuilder()
        .setCredits(Credits.newBuilder().setItems(items).setBytes(bytes))
        .build();
  }

  static InvokeServerFrame branch() {
    return InvokeServerFrame.newBuilder().setBranch(BranchResult.getDefaultInstance()).build();
  }

  static InvokeServerFrame empty() {
    return InvokeServerFrame.getDefaultInstance();
  }

  static InvokeServerFrame ok(String payload) {
    return ended(
        Outcome.newBuilder()
            .setCode(io.github.naharoo.ostrel.sdk.wire.OutcomeCode.OK)
            .setExecuted(io.github.naharoo.ostrel.sdk.wire.Executed.YES),
        payload);
  }

  static InvokeServerFrame failed(
      io.github.naharoo.ostrel.sdk.wire.OutcomeCode code,
      io.github.naharoo.ostrel.sdk.wire.Executed executed) {
    return ended(Outcome.newBuilder().setCode(code).setExecuted(executed).setAttempts(1), "");
  }

  static InvokeServerFrame appError(String type, String payload) {
    return ended(
        Outcome.newBuilder()
            .setCode(io.github.naharoo.ostrel.sdk.wire.OutcomeCode.APP_ERROR)
            .setExecuted(io.github.naharoo.ostrel.sdk.wire.Executed.YES)
            .setAppError(
                AppError.newBuilder()
                    .setType(type)
                    .setPayload(ByteString.copyFromUtf8(payload))
                    .setMessage("declared")),
        "");
  }

  private static InvokeServerFrame ended(Outcome.Builder outcome, String payload) {
    return InvokeServerFrame.newBuilder()
        .setFinal(
            Final.newBuilder().setOutcome(outcome).setPayload(ByteString.copyFromUtf8(payload)))
        .build();
  }
}
