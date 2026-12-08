//! An address nothing listens on.

use std::error::Error;
use std::net::SocketAddr;

/// An address that refuses every connection for as long as the returned socket lives: it is bound, so no other
/// process can take its port, and it never listens.
pub(crate) fn refusing() -> Result<(tokio::net::TcpSocket, SocketAddr), Box<dyn Error>> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.bind("127.0.0.1:0".parse()?)?;
    let address = socket.local_addr()?;
    Ok((socket, address))
}
