use std::time::Duration;

use serde::Deserialize;

use crate::HostPort;

/// `node`: graceful drain of one node.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NodeConfig {
    #[serde(with = "crate::duration")]
    pub drain_timeout: Duration,
    #[serde(with = "crate::duration")]
    pub stream_drain_grace: Duration,
}

impl Default for NodeConfig {
    fn default() -> Self {
        Self {
            drain_timeout: Duration::from_secs(30),
            stream_drain_grace: Duration::from_secs(5),
        }
    }
}

/// `ops`: the probes and metrics port.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OpsConfig {
    pub bind: HostPort,
}

impl Default for OpsConfig {
    fn default() -> Self {
        Self {
            bind: HostPort::all_interfaces(9090),
        }
    }
}

/// `housekeeping`: reapers, sweepers, polling and watchdog timings.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HousekeepingConfig {
    #[serde(with = "crate::duration")]
    pub reaper_interval: Duration,
    pub reaper_batch: u32,
    #[serde(with = "crate::duration")]
    pub sweep_interval: Duration,
    pub sweep_batch: u32,
    #[serde(with = "crate::duration")]
    pub poll_interval: Duration,
    #[serde(with = "crate::duration")]
    pub contracts_poll_interval: Duration,
    #[serde(with = "crate::duration")]
    pub dispatch_grace: Duration,
    #[serde(with = "crate::duration")]
    pub wait_recheck_interval: Duration,
    /// Unset means stopping attempts are held until their handler ends.
    #[serde(with = "crate::duration::option")]
    pub stop_grace: Option<Duration>,
    #[serde(with = "crate::duration")]
    pub claim_grace: Duration,
    #[serde(with = "crate::duration")]
    pub invoke_keepalive_interval: Duration,
}

impl Default for HousekeepingConfig {
    fn default() -> Self {
        Self {
            reaper_interval: Duration::from_secs(1),
            reaper_batch: 100,
            sweep_interval: Duration::from_secs(30),
            sweep_batch: 1000,
            poll_interval: Duration::from_secs(1),
            contracts_poll_interval: Duration::from_secs(10),
            dispatch_grace: Duration::from_secs(5),
            wait_recheck_interval: Duration::from_secs(2),
            stop_grace: None,
            claim_grace: Duration::from_secs(5),
            invoke_keepalive_interval: Duration::from_secs(30),
        }
    }
}

#[cfg(test)]
#[path = "node_test.rs"]
mod node_test;
