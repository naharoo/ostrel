/// An address that refuses every connection for as long as the returned socket lives: it is bound, so no other
/// process can take its port, and it never listens.
pub(crate) fn refusing() -> (tokio::net::TcpSocket, std::net::SocketAddr) {
    let socket = tokio::net::TcpSocket::new_v4().expect("the test's own socket");
    socket
        .bind("127.0.0.1:0".parse().expect("an address"))
        .expect("the test's own port");
    let address = socket.local_addr().expect("the test's own address");
    (socket, address)
}

/// Tracing caches whether a callsite is enabled from the first thread that reaches it, and with one logger
/// alive that is the logger of that thread alone: a thread of another test that has none would cache
/// "disabled" for every test of the process. A logger every thread has, which writes nothing, keeps every
/// callsite enabled, so that the logger a test sets for its own thread sees what it should.
fn enable_every_callsite_for_every_thread() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        tracing::subscriber::set_global_default(tracing_subscriber::registry())
            .expect("no other logger is the default of the process");
    });
}

/// Makes `subscriber` the logger of the current thread until the guard is dropped.
pub(crate) fn set_logger(
    subscriber: impl tracing::Subscriber + Send + Sync + 'static,
) -> tracing::subscriber::DefaultGuard {
    enable_every_callsite_for_every_thread();
    tracing::subscriber::set_default(subscriber)
}

/// Runs `run` with `subscriber` as the logger of the current thread.
pub(crate) fn with_logger<T>(
    subscriber: impl tracing::Subscriber + Send + Sync + 'static,
    run: impl FnOnce() -> T,
) -> T {
    enable_every_callsite_for_every_thread();
    tracing::subscriber::with_default(subscriber, run)
}

#[cfg(test)]
#[path = "test_support_test.rs"]
mod test_support_test;
