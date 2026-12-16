//! The items of a channel as the real writer and the real reader keep them: sealed in the Backend, charged what
//! the client sent, and opened only where they were sealed for.

use std::sync::Arc;

use bytes::Bytes;
use ostrel_backend::types::{AppendResult, StreamDirection, StreamItem, StreamRef};
use ostrel_backend::{Backend, Clock};
use ostrel_crypto::ProviderError;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;

use crate::payload_seal::SealFailure;
use crate::stream_reader::{ChannelReader, ReadFailed};
use crate::stream_seal::ChannelPlace;
use crate::stream_writer::{ChannelWriter, WriteRefused};
use crate::test_backend::FakeBackend;
use crate::test_seal::{SealRig, reading_rig, seal_rig};
use crate::test_support::{CallSettings, PlainSealing, backend_clock, new_call, plain_place};

const PLAINTEXT: &[u8] = b"0123456789";

fn sealed_place(call_id: CallId) -> ChannelPlace {
    ChannelPlace {
        encrypt_payloads: true,
        ..plain_place(call_id)
    }
}

async fn channel_call(window: (u64, u64)) -> (FakeBackend, CallId) {
    let backend = FakeBackend::new(backend_clock());
    let mut call = new_call(CallSettings::default(), backend_clock().now());
    call.record.exchange_pattern = ExchangePattern::Channel.into();
    let call_id = call.call_id;
    backend
        .admit(call)
        .await
        .expect("the test call is admitted");
    for direction in [StreamDirection::Up, StreamDirection::Down] {
        backend
            .grant(&StreamRef { call_id, direction }, window.0, window.1)
            .await
            .expect("the test grant is taken");
    }
    (backend, call_id)
}

fn channel(call_id: CallId, direction: StreamDirection) -> StreamRef {
    StreamRef { call_id, direction }
}

async fn write_sealed(
    rig: &SealRig,
    backend: &FakeBackend,
    call_id: CallId,
    seq: u64,
) -> Result<(), WriteRefused> {
    let node = PlainSealing::sealing_by(Arc::clone(&rig.seal)).await;
    ChannelWriter::up(sealed_place(call_id))
        .item(backend, &node.sealer(), seq, Bytes::from_static(PLAINTEXT))
        .await
}

async fn stored_item(backend: &FakeBackend, stream: &StreamRef, seq: u64) -> (Bytes, u64) {
    let entries = backend.read(stream, seq, 1).await.expect("the item reads");
    match entries.into_iter().next() {
        Some(StreamItem::Item {
            payload, charged, ..
        }) => (payload, charged),
        other => panic!("no item at {seq}: {other:?}"),
    }
}

async fn read_as(
    rig: &SealRig,
    backend: &FakeBackend,
    place: ChannelPlace,
    direction: StreamDirection,
    from_seq: u64,
) -> Result<Vec<StreamItem>, ReadFailed> {
    let node = PlainSealing::sealing_by(Arc::clone(&rig.seal)).await;
    let mut reader = ChannelReader::new(place, direction, from_seq);
    reader
        .read(backend, &node.sealer())
        .await
        .map(|batch| batch.entries)
}

fn corrupt(read: &Result<Vec<StreamItem>, ReadFailed>) -> bool {
    matches!(read, Err(ReadFailed::Unopenable(SealFailure::Corrupt(_))))
}

#[tokio::test]
async fn an_item_is_an_envelope_in_the_backend_and_charged_the_bytes_the_client_sent() {
    let rig = seal_rig();
    let (backend, call_id) = channel_call((3, 10)).await;

    write_sealed(&rig, &backend, call_id, 1)
        .await
        .expect("an item of exactly the bytes granted is taken sealed");

    let up = channel(call_id, StreamDirection::Up);
    let (stored, charged) = stored_item(&backend, &up, 1).await;
    assert!(
        !stored
            .windows(PLAINTEXT.len())
            .any(|window| window == PLAINTEXT),
        "the plaintext is in the Backend"
    );
    assert!(stored.len() > PLAINTEXT.len(), "{} bytes", stored.len());
    assert_eq!(charged, 10);
    assert_eq!(
        backend
            .stream_state(&up)
            .await
            .expect("the state")
            .cum_bytes,
        10
    );
}

#[tokio::test]
async fn an_item_past_the_bytes_granted_is_refused_for_credit_though_the_envelope_is_what_is_stored()
 {
    let rig = seal_rig();
    let (backend, call_id) = channel_call((3, 10)).await;
    write_sealed(&rig, &backend, call_id, 1)
        .await
        .expect("the first item is taken");

    let refused = write_sealed(&rig, &backend, call_id, 2).await;

    assert!(
        matches!(refused, Err(WriteRefused::NoCredit)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_reader_gives_back_the_plaintext_and_the_bytes_it_was_charged() {
    let rig = seal_rig();
    let (backend, call_id) = channel_call((3, 10)).await;
    write_sealed(&rig, &backend, call_id, 1)
        .await
        .expect("the item is taken");

    let read = read_as(
        &rig,
        &backend,
        sealed_place(call_id),
        StreamDirection::Up,
        1,
    )
    .await
    .expect("the item opens");

    assert_eq!(
        read,
        vec![StreamItem::Item {
            seq: 1,
            payload: Bytes::from_static(PLAINTEXT),
            charged: 10,
        }]
    );
}

#[tokio::test]
async fn an_item_moved_to_another_call_fails_to_open_through_the_reader() {
    let rig = seal_rig();
    let (home, home_id) = channel_call((3, 100)).await;
    write_sealed(&rig, &home, home_id, 1)
        .await
        .expect("the item is taken");
    let (payload, charged) = stored_item(&home, &channel(home_id, StreamDirection::Up), 1).await;
    let (elsewhere, elsewhere_id) = channel_call((3, 100)).await;
    elsewhere
        .append(
            &channel(elsewhere_id, StreamDirection::Up),
            StreamItem::Item {
                seq: 1,
                payload,
                charged,
            },
        )
        .await
        .expect("the moved item is appended");

    let read = read_as(
        &rig,
        &elsewhere,
        sealed_place(elsewhere_id),
        StreamDirection::Up,
        1,
    )
    .await;

    assert!(corrupt(&read));
}

#[tokio::test]
async fn an_item_moved_to_the_other_direction_or_another_seq_fails_to_open_through_the_reader() {
    let rig = seal_rig();
    let (backend, call_id) = channel_call((3, 100)).await;
    write_sealed(&rig, &backend, call_id, 1)
        .await
        .expect("the item is taken");
    let up = channel(call_id, StreamDirection::Up);
    let (payload, charged) = stored_item(&backend, &up, 1).await;
    let copy = |seq| StreamItem::Item {
        seq,
        payload: payload.clone(),
        charged,
    };
    backend
        .append(&channel(call_id, StreamDirection::Down), copy(1))
        .await
        .expect("the copy down is appended");
    assert_eq!(
        backend
            .append(&up, copy(2))
            .await
            .expect("the copy is appended"),
        AppendResult::Ok
    );

    let down = read_as(
        &rig,
        &backend,
        sealed_place(call_id),
        StreamDirection::Down,
        1,
    )
    .await;
    let later = read_as(
        &rig,
        &backend,
        sealed_place(call_id),
        StreamDirection::Up,
        2,
    )
    .await;

    assert!(corrupt(&down), "moved to the other direction");
    assert!(corrupt(&later), "moved to another seq");
}

#[tokio::test]
async fn an_item_read_as_another_op_fails_to_open_through_the_reader() {
    let rig = seal_rig();
    let (backend, call_id) = channel_call((3, 100)).await;
    write_sealed(&rig, &backend, call_id, 1)
        .await
        .expect("the item is taken");
    let other_op = ChannelPlace {
        op: crate::test_support::op("acme.feed.v1.Feed/Other"),
        ..sealed_place(call_id)
    };

    let read = read_as(&rig, &backend, other_op, StreamDirection::Up, 1).await;

    assert!(corrupt(&read));
}

#[tokio::test]
async fn a_key_the_provider_cannot_give_fails_the_read_as_unavailable_and_moves_the_reader_nowhere()
{
    let rig = seal_rig();
    let (backend, call_id) = channel_call((3, 100)).await;
    write_sealed(&rig, &backend, call_id, 1)
        .await
        .expect("the item is taken");
    let reading = reading_rig(&rig);
    reading
        .provider
        .fail_next_unwraps([ProviderError::Unavailable {
            reason: "no route".to_owned(),
        }]);
    let node = PlainSealing::sealing_by(Arc::clone(&reading.seal)).await;
    let mut reader = ChannelReader::up(sealed_place(call_id), 1);

    let failed = reader.read(&backend, &node.sealer()).await;
    let again = reader.read(&backend, &node.sealer()).await;

    assert!(
        matches!(
            failed,
            Err(ReadFailed::Unopenable(SealFailure::KeyUnavailable {
                transient: true,
                ..
            }))
        ),
        "{failed:?}"
    );
    assert_eq!(
        again.expect("the next read opens it").entries.len(),
        1,
        "the reader stayed at the item it could not open"
    );
}

mod enumeration {
    use super::*;
    use crate::protected_fields::{Observed, Via, deferred, findings};
    use crate::test_backend::FakeCall;

    /// Every byte an adapter is handed to store the items of both channels of a call whose op encrypts or not.
    async fn handed_to_an_adapter(seal: Option<&SealRig>) -> Vec<u8> {
        let (backend, call_id) = channel_call((3, 100)).await;
        backend.take_calls();
        let node = match seal {
            Some(rig) => PlainSealing::sealing_by(Arc::clone(&rig.seal)).await,
            None => PlainSealing::new().await,
        };
        let place = ChannelPlace {
            encrypt_payloads: seal.is_some(),
            ..plain_place(call_id)
        };
        for writer in [
            ChannelWriter::up(place.clone()),
            ChannelWriter::down(place.clone()),
        ] {
            writer
                .item(&backend, &node.sealer(), 1, Bytes::from_static(PLAINTEXT))
                .await
                .expect("the item is taken");
        }
        backend
            .take_calls()
            .into_iter()
            .filter_map(|call| {
                let FakeCall::Append {
                    item: StreamItem::Item { payload, .. },
                    ..
                } = call
                else {
                    return None;
                };
                Some(payload.to_vec())
            })
            .flatten()
            .collect()
    }

    #[tokio::test]
    async fn no_item_of_a_stream_reaches_an_adapter_in_the_clear_with_encryption_on() {
        let unsealed_run = handed_to_an_adapter(None).await;
        let sealed_run = handed_to_an_adapter(Some(&seal_rig())).await;

        let seen = [Observed {
            field: "stream item",
            plain: PLAINTEXT.to_vec(),
            unsealed_run,
            sealed_run,
        }];

        assert_eq!(findings(Via::Stream, &seen), Vec::<String>::new());
        assert_eq!(deferred(), Vec::<(&str, &str)>::new());
    }
}

mod the_call_is_ended {
    use super::*;
    use crate::test_backend::FakeCall;
    use ostrel_backend::types::{Next, Resolve, ResolveReason, ResolveTarget};
    use ostrel_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};

    fn resolved(backend: &FakeBackend) -> Vec<Resolve> {
        backend
            .take_calls()
            .into_iter()
            .filter_map(|call| {
                let FakeCall::Resolve(resolve) = call else {
                    return None;
                };
                Some(resolve)
            })
            .collect()
    }

    fn ended(call_id: CallId, detail: &str, detail_code: &str) -> Resolve {
        Resolve {
            reason: ResolveReason::Fail {
                outcome: Outcome {
                    code: OutcomeCode::Internal.into(),
                    detail: detail.to_owned(),
                    detail_code: detail_code.to_owned(),
                    ..Outcome::default()
                },
            },
            target: ResolveTarget::Call(call_id),
            next: Next::Final,
        }
    }

    #[tokio::test]
    async fn a_stored_item_that_is_no_envelope_for_its_place_ends_the_call_payload_corrupt() {
        let rig = seal_rig();
        let (backend, call_id) = channel_call((3, 100)).await;
        backend
            .append(
                &channel(call_id, StreamDirection::Up),
                StreamItem::Item {
                    seq: 1,
                    payload: Bytes::from_static(b"not an envelope"),
                    charged: 15,
                },
            )
            .await
            .expect("the item is appended");
        backend.take_calls();
        let node = PlainSealing::sealing_by(Arc::clone(&rig.seal)).await;
        let mut reader = ChannelReader::up(sealed_place(call_id), 1);

        let read = reader
            .read_ending_the_call_of_an_unopenable_item(&backend, &node.sealer())
            .await;

        assert!(
            matches!(read, Err(ReadFailed::Unopenable(SealFailure::Corrupt(_)))),
            "{read:?}"
        );
        assert_eq!(
            resolved(&backend),
            vec![ended(
                call_id,
                "a payload of the call is not a valid envelope",
                "PAYLOAD_CORRUPT"
            )]
        );
    }

    #[tokio::test]
    async fn a_key_the_provider_cannot_give_ends_the_call_key_unavailable() {
        let rig = seal_rig();
        let (backend, call_id) = channel_call((3, 100)).await;
        write_sealed(&rig, &backend, call_id, 1)
            .await
            .expect("the item is taken");
        backend.take_calls();
        let reading = reading_rig(&rig);
        reading
            .provider
            .fail_next_unwraps([ProviderError::Unavailable {
                reason: "no route".to_owned(),
            }]);
        let node = PlainSealing::sealing_by(Arc::clone(&reading.seal)).await;
        let mut reader = ChannelReader::up(sealed_place(call_id), 1);

        let read = reader
            .read_ending_the_call_of_an_unopenable_item(&backend, &node.sealer())
            .await;

        assert!(
            matches!(
                read,
                Err(ReadFailed::Unopenable(SealFailure::KeyUnavailable { .. }))
            ),
            "{read:?}"
        );
        assert_eq!(
            resolved(&backend),
            vec![ended(
                call_id,
                "the key for the call's payloads is unavailable",
                "KEY_UNAVAILABLE"
            )]
        );
    }

    #[tokio::test]
    async fn an_item_that_opens_ends_nothing() {
        let rig = seal_rig();
        let (backend, call_id) = channel_call((3, 100)).await;
        write_sealed(&rig, &backend, call_id, 1)
            .await
            .expect("the item is taken");
        backend.take_calls();
        let node = PlainSealing::sealing_by(Arc::clone(&rig.seal)).await;
        let mut reader = ChannelReader::up(sealed_place(call_id), 1);

        let read = reader
            .read_ending_the_call_of_an_unopenable_item(&backend, &node.sealer())
            .await
            .expect("the item opens");

        assert_eq!(read.entries.len(), 1);
        assert_eq!(resolved(&backend), Vec::new());
    }
}
