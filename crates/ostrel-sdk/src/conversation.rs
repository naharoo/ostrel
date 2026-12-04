//! One `Invoke` or `Attach` stream as a request-response caller reads it: the frames it acts on, the
//! keepalives that only prove the gateway is alive, and the reasons the stream carries nothing more.

#[cfg(test)]
#[path = "conversation_test.rs"]
mod conversation_test;
