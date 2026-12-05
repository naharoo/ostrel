//! The end-to-end suite: every scenario needs Docker, and runs real node processes on a real Redis.

mod acceptance;
mod admission;
mod calls;
mod chaos;
mod clock;
mod deadlines;
mod drain;
mod handler_errors;
mod options;
mod payload_limits;
mod raw;
mod relay;
mod shipping;
mod support;
mod targeting;
