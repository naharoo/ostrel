package io.github.naharoo.ostrel.sdk;

/**
 * How an rpc ended without an answer, as far as the stream it ran on can tell.
 *
 * @param code the status code
 * @param message the status message, empty when none was given
 * @param writtenByGateway whether the gateway wrote the status: a status the transport made up
 *     because a connection broke is no answer of the gateway, whatever its words
 * @param provesNeverWritten whether no byte of the request could have reached a node, so that
 *     sending it again cannot run the op twice
 */
record RpcStatus(
    RpcCode code, String message, boolean writtenByGateway, boolean provesNeverWritten) {}
