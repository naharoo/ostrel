package io.github.naharoo.ostrel.testkit;

/** A node a starter launched: where it is reached, and how it is stopped. */
interface RunningNode {
  Endpoints endpoints();

  void stop();
}
