//! The loopback ports of one node.

/// The three ports one node binds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ports {
    pub data: u16,
    pub control: u16,
    pub ops: u16,
}

impl Ports {
    /// Every port left to the node: it binds port zero, and logs the ports it was given.
    pub const ANY: Self = Self {
        data: 0,
        control: 0,
        ops: 0,
    };

    /// The ports a node logged it bound, once it logged all three: its ops port, its control port and the data
    /// listener `listener`.
    pub fn bound_in(lines: &[String], listener: &str) -> Option<Self> {
        let bound: Vec<Bound> = lines.iter().filter_map(|line| Bound::of(line)).collect();
        let port_of = |wanted: &dyn Fn(&Bound) -> bool| {
            bound
                .iter()
                .find(|bound| wanted(bound))
                .map(|bound| bound.port)
        };
        Some(Self {
            data: port_of(&|bound| {
                bound.kind == "listener" && bound.listener.as_deref() == Some(listener)
            })?,
            control: port_of(&|bound| bound.kind == "control")?,
            ops: port_of(&|bound| bound.kind == "ops")?,
        })
    }

    /// The port the node logged it bound for the data listener `listener`, once it logged one.
    pub fn listener_in(lines: &[String], listener: &str) -> Option<u16> {
        lines
            .iter()
            .filter_map(|line| Bound::of(line))
            .find(|bound| bound.kind == "listener" && bound.listener.as_deref() == Some(listener))
            .map(|bound| bound.port)
    }

    pub fn all(self) -> [u16; 3] {
        [self.data, self.control, self.ops]
    }
}

/// One line a node logged to say which address it bound for which of its ports.
struct Bound {
    kind: String,
    listener: Option<String>,
    port: u16,
}

impl Bound {
    fn of(line: &str) -> Option<Self> {
        let line: serde_json::Value = serde_json::from_str(line).ok()?;
        if line.get("msg")?.as_str()? != "this node bound a port" {
            return None;
        }
        let address: std::net::SocketAddr = line.get("address")?.as_str()?.parse().ok()?;
        Some(Self {
            kind: line.get("port")?.as_str()?.to_owned(),
            listener: line
                .get("listener")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            port: address.port(),
        })
    }
}

#[cfg(test)]
#[path = "ports_test.rs"]
mod ports_test;
