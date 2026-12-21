package io.github.naharoo.ostrel.testkit;

/** The two ways to start a node: from a binary, and from an image. */
record Starters(NodeStarter binary, NodeStarter container) {
  static Starters real() {
    return new Starters(new BinaryStarter(), new ContainerStarter());
  }
}
