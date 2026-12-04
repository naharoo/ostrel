//! The access token every RPC of a client carries: fetched from the token endpoint before the first RPC, and
//! renewed once two thirds of its lifetime have passed.

#[cfg(test)]
#[path = "token_test.rs"]
mod token_test;
