//! End-to-end, multi-node, chaos and acceptance tests of the gateway: the harness they run on.
//!
//! A test starts a [`cluster::Cluster`] of `ostrel serve` processes on a Redis container, talks to it through
//! `ostrel-sdk` clients, and serves its ops from a responder that runs as a process of its own when the
//! scenario kills it.

pub mod armed_loops;
pub mod browser;
pub mod chaos;
pub mod chaos_backend;
pub mod cluster;
pub mod config_options;
pub mod consumer_exchange;
pub mod container_name;
pub mod descriptors;
pub mod dev_node;
pub mod file_time;
pub mod frame_relay;
pub mod gates;
pub mod guide_check;
pub mod h2_streams;
pub mod http_client;
pub mod interference;
pub mod issuer;
pub mod keycloak;
pub mod lease_jump;
pub mod metrics;
pub mod node;
pub mod node_config;
pub mod node_records;
pub mod persistence;
pub mod polyglot;
pub mod ports;
pub mod postgres;
pub mod probe;
pub mod proxy;
pub mod published_port;
pub mod raw_client;
pub mod reaper_passes;
pub mod redis;
pub mod registered_groups;
pub mod registration_credits;
pub mod replication;
pub mod resp;
pub mod responder_args;
pub mod responder_process;
pub mod retry_wait;
pub mod sentinel;
pub mod session_fence;
pub mod session_frames;
pub mod shared_clock;
pub mod stop_notice;
pub mod wait;
pub mod waiting_billing;
pub mod warehouse;
