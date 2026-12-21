package io.github.naharoo.ostrel.testkit;

/** A starter could not launch the node, and says why. */
final class NodeLaunchError extends RuntimeException {
  private static final long serialVersionUID = 1L;

  NodeLaunchError(String message) {
    super(message);
  }
}
