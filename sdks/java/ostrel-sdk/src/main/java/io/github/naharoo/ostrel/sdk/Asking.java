package io.github.naharoo.ostrel.sdk;

import java.util.concurrent.CompletableFuture;

/**
 * One rpc in flight.
 *
 * @param answer the answer, or an {@link RpcStatusException} saying how the rpc ended without one
 * @param connected completes once a connection took the headers of the request, and never if none
 *     did
 * @param generation the connection the rpc was sent on
 * @param <T> what the rpc answers
 */
record Asking<T>(
    CompletableFuture<T> answer, CompletableFuture<Void> connected, Generation generation) {}
