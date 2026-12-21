package io.github.naharoo.ostrel.sdk;

/**
 * Which connection of a client an rpc was sent on, so that a failure gives up the connection that
 * failed and not one made since.
 *
 * @param id the number of the connection, which grows with each one made
 */
record Generation(long id) {}
