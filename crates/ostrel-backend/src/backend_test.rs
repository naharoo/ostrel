use std::sync::Arc;

use super::*;
use crate::Clock;

fn assert_send<T: Send>(_: &T) {}

// Never called: compiling these is the check that the Backend port can be shared as `Arc<dyn Backend>` across
// tasks and that its futures can be awaited inside spawned tasks.
#[expect(dead_code, reason = "a compile-time check, not a runtime test")]
fn backend_futures_are_send(backend: &Arc<dyn Backend>, clock: &Arc<dyn Clock>) {
    assert_send(backend);
    assert_send(clock);
    assert_send(&backend.now());
    assert_send(&backend.subscribe(&[]));
    assert_send(&backend.layout_version());
}

#[test]
fn backend_is_usable_as_a_shared_trait_object() {
    let backend: Option<Arc<dyn Backend>> = None;

    assert!(backend.is_none());
}
