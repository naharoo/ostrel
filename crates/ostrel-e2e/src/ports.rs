//! The loopback ports of one node.

use std::collections::BTreeSet;
use std::net::TcpListener;

/// The three ports one node binds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ports {
    pub data: u16,
    pub control: u16,
    pub ops: u16,
}

impl Ports {
    /// Three distinct ports nothing listens on: all three are held at once, so that they cannot be one port,
    /// and released together.
    ///
    /// Another process may take one before the node binds it, which the node's start notices and answers with
    /// another allocation: `serve` has no way to report the ports it bound.
    pub fn allocate() -> std::io::Result<Self> {
        let held = [bound()?, bound()?, bound()?];
        let ports = held
            .iter()
            .map(|listener| listener.local_addr().map(|address| address.port()))
            .collect::<Result<Vec<_>, _>>()?;
        let distinct: BTreeSet<_> = ports.iter().copied().collect();
        debug_assert_eq!(distinct.len(), ports.len());
        match ports.as_slice() {
            [data, control, ops] => Ok(Self {
                data: *data,
                control: *control,
                ops: *ops,
            }),
            _other => Err(std::io::Error::other(
                "three listeners gave other than three ports",
            )),
        }
    }

    pub fn all(self) -> [u16; 3] {
        [self.data, self.control, self.ops]
    }
}

fn bound() -> std::io::Result<TcpListener> {
    TcpListener::bind("127.0.0.1:0")
}

#[cfg(test)]
#[path = "ports_test.rs"]
mod ports_test;
