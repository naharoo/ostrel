package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.MessageLite;
import java.util.List;
import java.util.Optional;

/**
 * How a Broadcast ended: its outcome as a whole and every branch its decision lists, in the order
 * of the dispatch. A call that failed keeps the branches received before it did.
 *
 * @param <Res> the response message of the op
 */
public final class Collected<Res extends MessageLite> {
  private final Completion outcome;
  private final Op<?, Res, ?> op;
  private final Optional<CallId> callId;
  private final List<Branch<Res>> branches;

  Collected(BroadcastEnd end, Op<?, Res, ?> op, Optional<CallId> callId) {
    this.outcome = end.outcome();
    this.op = op;
    this.callId = callId;
    this.branches =
        end.branches().stream().map(branch -> new Branch<>(branch, op, callId)).toList();
  }

  /**
   * The response the collect rule of the op chose for the call as a whole.
   *
   * @return the response
   * @throws CallException if the call ended without one
   */
  public Res response() {
    return op.resolve(outcome, callId);
  }

  /**
   * Every branch of the call.
   *
   * @return the branches
   */
  public List<Branch<Res>> branches() {
    return branches;
  }
}
