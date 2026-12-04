//! What a caller needs to reach Ostrel: the endpoint, the token endpoint, the credentials a client
//! authenticates with and the roots its certificate is verified against. Every setting has an environment
//! variable, and a setting given in code wins over it.

#[cfg(test)]
#[path = "config_test.rs"]
mod config_test;
