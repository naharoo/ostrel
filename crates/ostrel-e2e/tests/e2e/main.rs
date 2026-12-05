//! The end-to-end suite: every scenario needs Docker, and runs real node processes on a real Redis.

mod acceptance;
mod admission;
mod attach;
mod auth;
mod calls;
mod cancel;
mod cancel_reason;
mod chaos;
mod clock;
mod cluster_deaths;
mod contract_cli;
mod contract_revisions;
mod control_port;
mod deadlines;
mod drain;
mod handler_errors;
mod key_rotation;
mod operations;
mod options;
mod payload_limits;
mod raw;
mod reattach;
mod registration;
mod relay;
mod responder_drain;
mod responders;
mod result_replay;
mod retention;

mod session;
mod shipping;
mod support;
mod targeting;
mod token_endpoint;
mod tokens;
mod valkey;
