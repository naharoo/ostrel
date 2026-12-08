use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::{Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::node_clock::{NodeClock, system_time};
use ostrel_proto::identifiers::Ts;

use super::wall_clock;

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

async fn node_clock_on(local: &Arc<ManualClock>) -> &'static NodeClock {
    let backend = MemoryBackend::new(Arc::clone(local) as Arc<dyn Clock>);
    Box::leak(Box::new(
        NodeClock::sync(Arc::clone(local) as Arc<dyn Clock>, &backend)
            .await
            .unwrap(),
    ))
}

#[tokio::test]
async fn the_time_tokens_are_checked_against_is_the_time_of_the_nodes_injected_clock() {
    let local = Arc::new(ManualClock::new(ts(1_700_000_000_000_000)));
    let read = wall_clock(node_clock_on(&local).await);

    assert_eq!(read(), system_time(ts(1_700_000_000_000_000)));
    local.advance(Duration::from_secs(33)).unwrap();
    assert_eq!(read(), system_time(ts(1_700_000_033_000_000)));
}
