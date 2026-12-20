package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.MessageLite;
import java.util.Optional;

/**
 * One branch of a Broadcast: the group of responders that served it and how it ended.
 *
 * @param <Res> the response message of the op
 */
public final class Branch<Res extends MessageLite> {
  private final BranchEnd end;
  private final Op<?, Res, ?> op;
  private final Optional<CallId> callId;

  Branch(BranchEnd end, Op<?, Res, ?> op, Optional<CallId> callId) {
    this.end = end;
    this.op = op;
    this.callId = callId;
  }

  /**
   * The group of responders that served the branch.
   *
   * @return the group
   */
  public String group() {
    return end.group();
  }

  /**
   * The response of the branch.
   *
   * @return the response
   * @throws CallException if the branch ended without one
   */
  public Res response() {
    return op.resolve(end.completion(), callId);
  }
}
