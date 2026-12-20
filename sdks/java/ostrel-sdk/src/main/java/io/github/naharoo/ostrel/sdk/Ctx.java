package io.github.naharoo.ostrel.sdk;

/**
 * What a handler is told about the invocation it serves. The runtime builds one from each
 * invocation; no handler can build its own.
 */
public final class Ctx {
  private final String callId;
  private final String branch;
  private final int attempt;
  private final OpId op;

  Ctx(String callId, String branch, int attempt, OpId op) {
    this.callId = callId;
    this.branch = branch;
    this.attempt = attempt;
    this.op = op;
  }

  /**
   * The call the invocation belongs to.
   *
   * @return the call id
   */
  public String callId() {
    return callId;
  }

  /**
   * The branch of a Broadcast the invocation belongs to, empty for a unicast call.
   *
   * @return the group, or empty
   */
  public String branch() {
    return branch;
  }

  /**
   * The number of the attempt, from 1.
   *
   * @return the attempt
   */
  public int attempt() {
    return attempt;
  }

  /**
   * The op invoked.
   *
   * @return the op id
   */
  public String op() {
    return op.toString();
  }
}
