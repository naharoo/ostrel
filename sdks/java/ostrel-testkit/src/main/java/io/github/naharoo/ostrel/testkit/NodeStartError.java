package io.github.naharoo.ostrel.testkit;

/** No node could be started from the source the environment chose. */
public final class NodeStartError extends RuntimeException {
  private static final long serialVersionUID = 1L;

  NodeStartError(NodeSource source, NodeLaunchError cause) {
    super(
        "the node could not be started from " + source.describe() + ": " + cause.getMessage(),
        cause);
  }
}
