use serde::{Deserialize, Serialize};

use crate::{ConfigDuration, HostPort};

/// `node`: graceful drain of one node.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct NodeConfig {
    pub drain_timeout: ConfigDuration,
    pub stream_drain_grace: ConfigDuration,
    /// How long past `drain_timeout` a node still takes to stop: it bounds the wait for the connections it cut to
    /// close, for the housekeeping to stop, for the lease to be given up and for the ops port to stop before its
    /// connections are cut. The whole shutdown ends no later than `drain_timeout` plus this.
    pub shutdown_grace: ConfigDuration,
    /// How long a draining node goes on accepting connections after it marked itself not ready, so that a
    /// Service or a load balancer that withdraws it later than the mark does not send connections to a node
    /// that refuses them. Zero stops accepting at once.
    pub ready_grace: ConfigDuration,
    /// How many admissions of this node may wait for a place under `admission_max_in_flight`; one more is
    /// refused before any Backend command.
    pub admission_queue_bound: u32,
    /// How many admissions of this node are with the Backend at once. Renewals, completions and claims are not
    /// counted.
    pub admission_max_in_flight: u32,
}

impl Default for NodeConfig {
    fn default() -> Self {
        Self {
            drain_timeout: ConfigDuration::from_secs(30),
            stream_drain_grace: ConfigDuration::from_secs(5),
            shutdown_grace: ConfigDuration::from_secs(5),
            ready_grace: ConfigDuration::from_secs(0),
            admission_queue_bound: 8192,
            admission_max_in_flight: 128,
        }
    }
}

/// `ops`: the probes and metrics port.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct HousekeepingConfig {
    pub reaper_interval: ConfigDuration,
    pub reaper_batch: u32,
    pub sweep_interval: ConfigDuration,
    pub sweep_batch: u32,
    pub poll_interval: ConfigDuration,
    pub contracts_poll_interval: ConfigDuration,
    pub dispatch_grace: ConfigDuration,
    pub wait_recheck_interval: ConfigDuration,
    /// Unset means stopping attempts are held until their handler ends.
    pub stop_grace: Option<ConfigDuration>,
    pub claim_grace: ConfigDuration,
    pub invoke_keepalive_interval: ConfigDuration,
    /// How many extra shares an `ANY` call's draw gives each eligible group that the admitting node holds a
    /// registration with credits of; zero draws every eligible group alike.
    pub local_group_weight: u32,
}

impl Default for HousekeepingConfig {
    fn default() -> Self {
        Self {
            reaper_interval: ConfigDuration::from_secs(1),
            reaper_batch: 100,
            sweep_interval: ConfigDuration::from_secs(30),
            sweep_batch: 1000,
            poll_interval: ConfigDuration::from_secs(1),
            contracts_poll_interval: ConfigDuration::from_secs(10),
            dispatch_grace: ConfigDuration::from_secs(5),
            wait_recheck_interval: ConfigDuration::from_secs(2),
            stop_grace: None,
            claim_grace: ConfigDuration::from_secs(5),
            invoke_keepalive_interval: ConfigDuration::from_secs(30),
            local_group_weight: 0,
        }
    }
}

#[cfg(test)]
#[path = "node_test.rs"]
mod node_test;
