package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.MessageLite;
import java.util.Optional;
import java.util.function.Consumer;

/**
 * The branches of a Broadcast as each ends. A branch a re-attached stream carries again is yielded
 * once.
 *
 * @param <Res> the response message of the op
 */
public final class Branches<Res extends MessageLite> {
  private final BroadcastCall call;
  private final Op<?, Res, ?> op;
  private final Calls calls;
  private final CallId callId;
  private final Consumer<ProgressReport> observer;

  Branches(
      BroadcastCall call,
      Op<?, Res, ?> op,
      Calls calls,
      CallId callId,
      Consumer<ProgressReport> observer) {
    this.call = call;
    this.op = op;
    this.calls = calls;
    this.callId = callId;
    this.observer = observer;
  }

  /**
   * The call a re-attach names and a cancel selects.
   *
   * @return the call id
   */
  public CallId callId() {
    return callId;
  }

  /**
   * Waits for the next branch to end.
   *
   * @return the branch, or nothing once the call is decided or cannot be followed any further
   */
  public Optional<Branch<Res>> next() {
    return call.nextBranch(observer).map(end -> new Branch<>(end, op, Optional.of(callId)));
  }

  /**
   * Waits for the call to be decided.
   *
   * @return how the call ended, with every branch of it
   */
  public Collected<Res> collect() {
    BroadcastEnd end = call.collect(observer);
    call.close();
    return new Collected<>(end, op, Optional.of(callId));
  }

  /**
   * Asks Ostrel to stop the call, for every party waiting on it.
   *
   * @param reason why, at most 256 characters
   * @return where the call stands afterwards
   * @throws IllegalArgumentException if the reason is longer than the gateway keeps
   * @throws CallException if the gateway could not be asked
   */
  public CallSnapshot cancel(String reason) {
    try {
      return calls.cancel(callId, reason);
    } catch (RpcFailed failed) {
      throw new CallException(Failure.interrupted(failed.onAttach()), Optional.of(callId));
    }
  }
}
