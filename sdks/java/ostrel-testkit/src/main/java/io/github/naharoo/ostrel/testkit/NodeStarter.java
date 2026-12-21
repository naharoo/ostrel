package io.github.naharoo.ostrel.testkit;

/** Launches a node from one kind of {@link NodeSource}, and says why when it cannot. */
interface NodeStarter {
  /**
   * Launches the node of `source`.
   *
   * @param source the source; a starter refuses a source of the other kind
   * @return the running node
   * @throws NodeLaunchError if the node could not be launched
   */
  RunningNode start(NodeSource source);
}
