package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.AttemptHeartbeat;
import io.github.naharoo.ostrel.sdk.wire.Deregister;
import io.github.naharoo.ostrel.sdk.wire.Drain;
import io.github.naharoo.ostrel.sdk.wire.GrantInvocations;
import io.github.naharoo.ostrel.sdk.wire.Heartbeat;
import io.github.naharoo.ostrel.sdk.wire.ReAuth;
import io.github.naharoo.ostrel.sdk.wire.Register;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import io.github.naharoo.ostrel.sdk.wire.SessionCredits;
import io.github.naharoo.ostrel.sdk.wire.SessionItem;
import java.util.Collection;
import java.util.TreeSet;

/** The frames a responder writes to the node. */
final class SessionFrames {
  private SessionFrames() {}

  static SessionClientFrame register(Register register) {
    return SessionClientFrame.newBuilder().setRegister(register).build();
  }

  static SessionClientFrame grant(RegId regId, int credits) {
    return SessionClientFrame.newBuilder()
        .setGrant(GrantInvocations.newBuilder().setRegId(regId.value()).setN(credits))
        .build();
  }

  /** A heartbeat that lists the attempts in flight by call, then branch, then number. */
  static SessionClientFrame heartbeat(Collection<AttemptKey> inFlight) {
    Heartbeat.Builder heartbeat = Heartbeat.newBuilder();
    for (AttemptKey attempt : new TreeSet<>(inFlight)) {
      heartbeat.addInFlight(AttemptHeartbeat.newBuilder().setRef(attempt.toWire()));
    }
    return SessionClientFrame.newBuilder().setHeartbeat(heartbeat).build();
  }

  /** The result of an attempt. */
  static SessionClientFrame result(AttemptKey attempt, Reported reported) {
    return SessionClientFrame.newBuilder().setResult(reported.toWire(attempt)).build();
  }

  /** The heartbeat that carries what one attempt reported, and no other attempt. */
  static SessionClientFrame progressHeartbeat(AttemptKey attempt, Progress progress) {
    io.github.naharoo.ostrel.sdk.wire.Progress.Builder wire =
        io.github.naharoo.ostrel.sdk.wire.Progress.newBuilder().setMessage(progress.message());
    progress.percent().ifPresent(wire::setPercent);
    return SessionClientFrame.newBuilder()
        .setHeartbeat(
            Heartbeat.newBuilder()
                .addInFlight(
                    AttemptHeartbeat.newBuilder().setRef(attempt.toWire()).setProgress(wire)))
        .build();
  }

  /** One item of a stream, which the responder writes to the channel down. */
  static SessionClientFrame streamItem(AttemptKey attempt, long seq, ByteString payload) {
    return SessionClientFrame.newBuilder()
        .setItem(SessionItem.newBuilder().setRef(attempt.toWire()).setSeq(seq).setPayload(payload))
        .build();
  }

  /** What the responder grants its caller to send on the channel up, added to what it granted. */
  static SessionClientFrame streamCredits(AttemptKey attempt, int items, long bytes) {
    return SessionClientFrame.newBuilder()
        .setStreamCredits(
            SessionCredits.newBuilder().setRef(attempt.toWire()).setItems(items).setBytes(bytes))
        .build();
  }

  static SessionClientFrame drain() {
    return SessionClientFrame.newBuilder().setDrain(Drain.getDefaultInstance()).build();
  }

  static SessionClientFrame deregister(RegId regId) {
    return SessionClientFrame.newBuilder()
        .setDeregister(Deregister.newBuilder().setRegId(regId.value()))
        .build();
  }

  static SessionClientFrame reauth(AccessToken token) {
    return SessionClientFrame.newBuilder()
        .setReauth(ReAuth.newBuilder().setAccessToken(token.expose()))
        .build();
  }
}
