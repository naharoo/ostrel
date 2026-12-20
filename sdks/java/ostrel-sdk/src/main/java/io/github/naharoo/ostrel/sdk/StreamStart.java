package io.github.naharoo.ostrel.sdk;

/**
 * What the invocation of a streaming op says of its channels and the limits of its items. A node
 * that named no limits imposes none.
 *
 * @param kind the channels
 * @param firstItemCarried whether the payload of the invocation is the first item of the caller
 * @param credits the items the caller granted the responder
 * @param creditBytes the bytes the caller granted the responder
 * @param maxItemBytes the largest item allowed, unsigned
 * @param maxItems the most items allowed, unsigned, zero for no limit
 */
record StreamStart(
    StreamKind kind,
    boolean firstItemCarried,
    int credits,
    long creditBytes,
    long maxItemBytes,
    long maxItems) {}
