package io.github.naharoo.ostrel.sdk;

/**
 * What the handle that reads a call's stream can follow, which is what the rpc that opened the
 * stream lists in its capabilities: a node sends a Broadcast's branch frames only to a stream that
 * can read them.
 */
enum Following {
  /** The call's progress and its one result. */
  RESULT,
  /** The call's progress, each branch of a Broadcast as it ends, and its decision. */
  BRANCHES
}
