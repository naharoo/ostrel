use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::Clock as _;
use ostrel_backend::types::StreamDirection;
use ostrel_crypto::{ProviderError, Purpose};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

use super::*;
use crate::node_clock::NodeClock;
use crate::payload_seal::{PayloadSeal, Place, SealFailure};
use crate::test_backend::FakeBackend;
use crate::test_seal::{SealRig, reading_rig, seal_rig};
use crate::test_support::{AutoClock, auto_local_clock, backend_clock, op};

const ITEM: &[u8] = b"the item marker";
const OP: &str = "acme.feed.v1.Feed/Chat";
const TENANT: &str = "acme";

fn place(call_id: CallId, encrypt_payloads: bool, deadline: Ts) -> ChannelPlace {
    ChannelPlace {
        call_id,
        op: op(OP),
        tenant: TENANT.to_owned(),
        encrypt_payloads,
        deadline,
    }
}

fn raw_place(call_id: &str, purpose: Purpose, seq: u64) -> Place<'_> {
    Place {
        call_id,
        op_id: OP,
        tenant: TENANT,
        purpose,
        seq,
    }
}

fn unavailable() -> ProviderError {
    ProviderError::Unavailable {
        reason: "no route".to_owned(),
    }
}

/// A node whose clocks run on paused time, and the deadline of a call due `due_in` from now.
async fn node(due_in: Duration) -> (NodeClock, Arc<AutoClock>, Ts) {
    let backend_time = backend_clock();
    let local = auto_local_clock();
    let backend = FakeBackend::new(Arc::clone(&backend_time));
    let clock = NodeClock::sync(
        Arc::clone(&local) as Arc<dyn ostrel_backend::Clock>,
        &backend,
    )
    .await
    .expect("the fake Backend answers its time");
    let deadline = Ts::try_from(
        backend_time.now().unix_micros()
            + i64::try_from(due_in.as_micros()).expect("a test duration fits"),
    )
    .expect("a deadline");
    (clock, local, deadline)
}

async fn item_of(rig: &SealRig, call_id: CallId, direction: StreamDirection, seq: u64) -> Bytes {
    let (clock, _local, deadline) = node(Duration::from_secs(30)).await;
    StreamSealer::new(&rig.seal, &clock)
        .seal_item(
            &place(call_id, true, deadline),
            direction,
            seq,
            Bytes::from_static(ITEM),
        )
        .await
        .expect("the item seals")
}

#[tokio::test]
async fn an_item_up_is_an_envelope_that_opens_only_as_item_up_of_its_seq_in_its_call() {
    let rig = seal_rig();
    let call_id = CallId::generate();
    let sealed = item_of(&rig, call_id, StreamDirection::Up, 3).await;

    assert!(
        !sealed.windows(ITEM.len()).any(|window| window == ITEM),
        "the plaintext is in the envelope"
    );
    let id = call_id.to_string();
    let opened = rig
        .seal
        .open(true, &raw_place(&id, Purpose::ItemUp, 3), sealed.clone())
        .await
        .expect("it opens where it was sealed for");
    assert_eq!(opened.as_ref(), ITEM);
    for (purpose, seq) in [
        (Purpose::ItemUp, 4),
        (Purpose::ItemUp, 0),
        (Purpose::ItemDown, 3),
        (Purpose::Request, 3),
    ] {
        let refused = rig
            .seal
            .open(true, &raw_place(&id, purpose, seq), sealed.clone())
            .await;
        assert!(
            matches!(refused, Err(SealFailure::Corrupt(_))),
            "{purpose:?} {seq}: {refused:?}"
        );
    }
}

#[tokio::test]
async fn an_item_down_is_an_envelope_that_opens_only_as_item_down() {
    let rig = seal_rig();
    let call_id = CallId::generate();
    let sealed = item_of(&rig, call_id, StreamDirection::Down, 1).await;

    let id = call_id.to_string();
    let opened = rig
        .seal
        .open(true, &raw_place(&id, Purpose::ItemDown, 1), sealed.clone())
        .await
        .expect("it opens where it was sealed for");
    assert_eq!(opened.as_ref(), ITEM);
    let refused = rig
        .seal
        .open(true, &raw_place(&id, Purpose::ItemUp, 1), sealed)
        .await;
    assert!(
        matches!(refused, Err(SealFailure::Corrupt(_))),
        "{refused:?}"
    );
}

#[tokio::test]
async fn an_item_opens_for_the_reader_of_its_channel_and_seq_and_for_no_other() {
    let rig = seal_rig();
    let call_id = CallId::generate();
    let (clock, _local, deadline) = node(Duration::from_secs(30)).await;
    let node_sealer = StreamSealer::new(&rig.seal, &clock);
    let sealed = item_of(&rig, call_id, StreamDirection::Up, 2).await;
    let here = place(call_id, true, deadline);

    let opened = node_sealer
        .open_item(&here, StreamDirection::Up, 2, sealed.clone())
        .await
        .expect("the item opens");
    assert_eq!(opened.as_ref(), ITEM);

    let elsewhere = place(CallId::generate(), true, deadline);
    for (place, direction, seq) in [
        (&here, StreamDirection::Up, 3),
        (&here, StreamDirection::Down, 2),
        (&elsewhere, StreamDirection::Up, 2),
    ] {
        let refused = node_sealer
            .open_item(place, direction, seq, sealed.clone())
            .await;
        assert!(
            matches!(refused, Err(SealFailure::Corrupt(_))),
            "{direction:?} {seq}: {refused:?}"
        );
    }
    let not_an_envelope = node_sealer
        .open_item(&here, StreamDirection::Up, 2, Bytes::from_static(ITEM))
        .await;
    assert!(
        matches!(not_an_envelope, Err(SealFailure::Corrupt(_))),
        "{not_an_envelope:?}"
    );
}

#[tokio::test]
async fn an_op_that_does_not_encrypt_keeps_its_items_in_the_clear() {
    let rig = seal_rig();
    let (clock, _local, deadline) = node(Duration::from_secs(30)).await;
    let sealer = StreamSealer::new(&rig.seal, &clock);
    let here = place(CallId::generate(), false, deadline);

    for direction in [StreamDirection::Up, StreamDirection::Down] {
        let stored = sealer
            .seal_item(&here, direction, 1, Bytes::from_static(ITEM))
            .await
            .expect("an item passes");
        assert_eq!(stored.as_ref(), ITEM, "{direction:?}");
        let read = sealer
            .open_item(&here, direction, 1, stored)
            .await
            .expect("an item passes");
        assert_eq!(read.as_ref(), ITEM, "{direction:?}");
    }
    assert_eq!(rig.provider.asked(), 0);
}

#[tokio::test]
async fn without_a_key_provider_an_item_is_kept_as_it_is_even_for_an_op_that_encrypts() {
    let seal = PayloadSeal::disabled();
    let (clock, _local, deadline) = node(Duration::from_secs(30)).await;
    let sealer = StreamSealer::new(&seal, &clock);

    let stored = sealer
        .seal_item(
            &place(CallId::generate(), true, deadline),
            StreamDirection::Up,
            1,
            Bytes::from_static(ITEM),
        )
        .await
        .expect("an item passes");

    assert_eq!(stored.as_ref(), ITEM);
}

#[tokio::test(start_paused = true)]
async fn a_key_the_provider_could_not_give_at_first_is_asked_again_and_the_item_opens() {
    let sealing = seal_rig();
    let reading = reading_rig(&sealing);
    let call_id = CallId::generate();
    let sealed = item_of(&sealing, call_id, StreamDirection::Up, 1).await;
    reading
        .provider
        .fail_next_unwraps([unavailable(), unavailable()]);
    let (clock, local, deadline) = node(Duration::from_secs(30)).await;
    let started = local.now();

    let opened = StreamSealer::new(&reading.seal, &clock)
        .open_item(
            &place(call_id, true, deadline),
            StreamDirection::Up,
            1,
            sealed,
        )
        .await
        .expect("the item opens at the third try");

    assert_eq!(opened.as_ref(), ITEM);
    assert_eq!(reading.provider.unwrapped(), 3);
    assert_eq!(
        local.now().unix_micros() - started.unix_micros(),
        100_000,
        "two waits of the backoff floor"
    );
}

#[tokio::test(start_paused = true)]
async fn a_key_the_provider_could_not_give_at_first_is_asked_again_and_the_item_seals() {
    let rig = seal_rig();
    rig.provider.fail_next([unavailable(), unavailable()]);
    let call_id = CallId::generate();
    let (clock, local, deadline) = node(Duration::from_secs(30)).await;
    let started = local.now();

    let sealed = StreamSealer::new(&rig.seal, &clock)
        .seal_item(
            &place(call_id, true, deadline),
            StreamDirection::Down,
            1,
            Bytes::from_static(ITEM),
        )
        .await
        .expect("the item seals at the third try");

    assert_ne!(sealed.as_ref(), ITEM);
    assert_eq!(rig.provider.asked(), 3);
    assert_eq!(
        local.now().unix_micros() - started.unix_micros(),
        100_000,
        "two waits of the backoff floor"
    );
}

#[tokio::test(start_paused = true)]
async fn a_provider_that_stays_unavailable_is_asked_until_a_wait_would_leave_under_a_try_floor_of_the_deadline()
 {
    for (due_ms, tries) in [(1000, 19), (999, 18)] {
        let sealing = seal_rig();
        let reading = reading_rig(&sealing);
        let call_id = CallId::generate();
        let sealed = item_of(&sealing, call_id, StreamDirection::Up, 1).await;
        reading.provider.fail_next_unwraps(vec![unavailable(); 100]);
        let (clock, _local, deadline) = node(Duration::from_millis(due_ms)).await;

        let refused = StreamSealer::new(&reading.seal, &clock)
            .open_item(
                &place(call_id, true, deadline),
                StreamDirection::Up,
                1,
                sealed,
            )
            .await
            .expect_err("the key never comes");

        assert!(refused.is_transient(), "{due_ms} ms: {refused:?}");
        assert_eq!(reading.provider.unwrapped(), tries, "{due_ms} ms");
    }
}

#[tokio::test(start_paused = true)]
async fn a_key_the_provider_refuses_is_not_asked_for_again() {
    let sealing = seal_rig();
    let reading = reading_rig(&sealing);
    let call_id = CallId::generate();
    let sealed = item_of(&sealing, call_id, StreamDirection::Up, 1).await;
    reading.provider.fail_next_unwraps([ProviderError::Refused {
        reason: "key disabled".to_owned(),
    }]);
    let (clock, _local, deadline) = node(Duration::from_secs(30)).await;

    let refused = StreamSealer::new(&reading.seal, &clock)
        .open_item(
            &place(call_id, true, deadline),
            StreamDirection::Up,
            1,
            sealed,
        )
        .await
        .expect_err("the key is refused");

    assert!(
        matches!(
            refused,
            SealFailure::KeyUnavailable {
                transient: false,
                ..
            }
        ),
        "{refused:?}"
    );
    assert_eq!(reading.provider.unwrapped(), 1);
}
