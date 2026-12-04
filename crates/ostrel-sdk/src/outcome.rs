//! How a request-response call ends: the response, an error the op declares, or the outcome Ostrel decided —
//! which the sdk stands in for when no `Final` frame of the gateway ever reached the caller.

#[cfg(test)]
#[path = "outcome_test.rs"]
mod outcome_test;
