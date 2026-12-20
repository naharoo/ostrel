package io.github.naharoo.ostrel.testkit;

/**
 * Where a started node is reached.
 *
 * @param host the host
 * @param dataPort the port of its data listener, which a client reaches
 * @param controlPort the port of its control port
 */
record Endpoints(String host, int dataPort, int controlPort) {}
