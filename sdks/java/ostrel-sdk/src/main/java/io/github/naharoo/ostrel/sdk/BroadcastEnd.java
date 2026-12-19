package io.github.naharoo.ostrel.sdk;

import java.util.List;

/**
 * How a Broadcast ended: the outcome of the call and every branch the decision lists, in the order
 * of the dispatch. A call that ended without a decision has the branches received so far.
 *
 * @param outcome how the call as a whole ended
 * @param branches the branches
 */
record BroadcastEnd(Completion outcome, List<BranchEnd> branches) {
  BroadcastEnd {
    branches = List.copyOf(branches);
  }
}
