//! What a Session was written ahead of the acknowledgement of a heartbeat.
//!
//! The node serves one Session's frames in order, so the frames a heartbeat's acknowledgement came after are all
//! that the node wrote before it: an invocation the clock made due may be among them, and then it is not the next
//! frame of the Session.

use ostrel_gateway_proto::ostrel::gateway::v1::{AttemptRef, session_server_frame::Frame};

/// The attempt of the first invocation among `written`.
pub fn invocation_in(written: &[Frame]) -> Option<AttemptRef> {
    written.iter().find_map(|frame| {
        let Frame::Invocation(invocation) = frame else {
            return None;
        };
        invocation.r#ref.clone()
    })
}

#[cfg(test)]
#[path = "session_frames_test.rs"]
mod session_frames_test;
