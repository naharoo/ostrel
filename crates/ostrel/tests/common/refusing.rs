//! An address nothing listens on.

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
