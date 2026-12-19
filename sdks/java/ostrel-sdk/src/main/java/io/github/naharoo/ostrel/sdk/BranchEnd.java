package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.BranchResult;
import io.github.naharoo.ostrel.sdk.wire.Final;

/**
 * One branch of a Broadcast: the group that served it and how it ended, which reads as the end of a
 * call of one responder.
 *
 * @param group the group of responders that served the branch
 * @param completion how the branch ended
 */
record BranchEnd(String group, Completion completion) {
  /** The branch a wire frame says ended, or why the frame is no branch. */
  static Either<BranchEnd, ProtocolViolation> of(BranchResult frame) {
    if (!frame.hasOutcome()) {
      return Either.right(ProtocolViolation.branchWithoutOutcome(frame.getGroup()));
    }
    return Either.left(
        new BranchEnd(
            frame.getGroup(),
            Completion.ofFinal(
                Final.newBuilder()
                    .setOutcome(frame.getOutcome())
                    .setPayload(frame.getPayload())
                    .build())));
  }
}
