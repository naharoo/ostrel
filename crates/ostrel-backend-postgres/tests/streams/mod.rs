//! The stream channels, the keys and the audit log against a real server, each contested point held open on a second
//! connection: an append and a grant wait for the call row and decide on what they find after the wait, a read and a
//! state never wait for it, a sweep passes a channel an append holds, and a key put while another is uncommitted
//! leaves the first.

use std::sync::Arc;
use std::time::Duration;

use crate::admission::call;
use crate::contention::{CONDITION_WITHIN, Gate, Rig, done, rig};
use bytes::Bytes;
use ostrel_backend::types::{
    AppendResult, CallSelector, CancelRequest, StreamDirection, StreamItem, StreamRef, StreamState,
    SweepKind, WrappedDek,
};
use ostrel_backend::{Backend, BoxError, Clock};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_values::DekId;
use tokio::task::JoinHandle;

const ONE_MINUTE_AND_A_SECOND: Duration = Duration::from_secs(61);

fn item(seq: u64, text: &'static str) -> StreamItem {
    StreamItem::Item {
        seq,
        payload: Bytes::from_static(text.as_bytes()),
        charged: u64::try_from(text.len()).unwrap_or(u64::MAX),
    }
}

fn up(call_id: CallId) -> StreamRef {
    StreamRef {
        call_id,
        direction: StreamDirection::Up,
    }
}

/// A channel call that is admitted, with credit for two items of ten bytes granted on its up channel.
async fn channel_call(rig: &Rig) -> Result<StreamRef, BoxError> {
    let mut new = call(None)?;
    new.record.exchange_pattern = ExchangePattern::Channel.into();
    rig.backend.admit(new.clone()).await?;
    let stream = up(new.call_id);
    rig.backend.grant(&stream, 2, 10).await?;
    Ok(stream)
}

fn appending(
    rig: &Rig,
    stream: &StreamRef,
    entry: StreamItem,
) -> JoinHandle<Result<AppendResult, ostrel_backend::BackendError>> {
    let backend = Arc::clone(&rig.backend);
    let stream = stream.clone();
    tokio::spawn(async move { backend.append(&stream, entry).await })
}

/// Holds the row of the call of `stream` on a second connection, as a transition that works on the call does.
async fn hold_call_row(rig: &Rig, stream: &StreamRef) -> Result<Gate, BoxError> {
    let gate = rig.gate().await?;
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".calls WHERE call_id = '{}' FOR UPDATE",
            rig.schema, stream.call_id
        ))
        .await?;
    Ok(gate)
}

/// Until `count` sessions wait for a lock in a call of `function`.
async fn until_waiting(
    rig: &Rig,
    watcher: &Gate,
    function: &str,
    count: i64,
) -> Result<(), BoxError> {
    tokio::time::timeout(CONDITION_WITHIN, async {
        while rig.waiting_in(watcher, function).await? < count {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok::<(), BoxError>(())
    })
    .await?
}

/// What `call` answers, or an error at once if it waits for a lock in `function`.
async fn passing<T: std::fmt::Debug + Send + 'static>(
    rig: &Rig,
    function: &str,
    call: impl Future<Output = T> + Send + 'static,
) -> Result<T, BoxError> {
    let watcher = rig.watcher().await?;
    let mut task = tokio::spawn(call);
    tokio::time::timeout(CONDITION_WITHIN, async {
        while !task.is_finished() {
            if rig.waiting_in(&watcher, function).await? > 0 {
                return Err::<T, BoxError>(
                    format!("the call to {function} waited for a lock instead of passing it")
                        .into(),
                );
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok((&mut task).await?)
    })
    .await?
}

async fn read_all(rig: &Rig, stream: &StreamRef) -> Result<Vec<StreamItem>, BoxError> {
    Ok(rig.backend.read(stream, 1, 100).await?)
}

async fn state_of(rig: &Rig, stream: &StreamRef) -> Result<StreamState, BoxError> {
    Ok(rig.backend.stream_state(stream).await?)
}

fn state(last_seq: u64, cum_bytes: u64) -> StreamState {
    StreamState {
        granted_seq: 2,
        granted_bytes: 10,
        last_seq,
        cum_bytes,
        closed: false,
        call_terminal: false,
    }
}

fn sorted(mut results: Vec<AppendResult>) -> Vec<AppendResult> {
    results.sort_by_key(|result| format!("{result:?}"));
    results
}

#[tokio::test]
async fn two_appends_of_one_entry_that_wait_for_the_call_row_take_it_once_and_the_other_is_a_duplicate()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let stream = channel_call(&rig).await?;
    let watcher = rig.watcher().await?;
    let gate = hold_call_row(&rig, &stream).await?;

    let first = appending(&rig, &stream, item(1, "abc"));
    let second = appending(&rig, &stream, item(1, "abc"));
    until_waiting(&rig, &watcher, "stream_append", 2).await?;
    gate.client.batch_execute("ROLLBACK").await?;
    let answers = vec![done(first).await??, done(second).await??];

    assert_eq!(
        sorted(answers),
        vec![AppendResult::Duplicate, AppendResult::Ok]
    );
    assert_eq!(state_of(&rig, &stream).await?, state(1, 3));
    assert_eq!(read_all(&rig, &stream).await?, vec![item(1, "abc")]);
    Ok(())
}

#[tokio::test]
async fn two_appends_of_different_entries_at_one_seq_that_wait_for_the_call_row_take_one_and_conflict_the_other()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let stream = channel_call(&rig).await?;
    let watcher = rig.watcher().await?;
    let gate = hold_call_row(&rig, &stream).await?;

    let first = appending(&rig, &stream, item(1, "abc"));
    let second = appending(&rig, &stream, item(1, "xyz"));
    until_waiting(&rig, &watcher, "stream_append", 2).await?;
    gate.client.batch_execute("ROLLBACK").await?;
    let answers = vec![done(first).await??, done(second).await??];

    assert_eq!(
        sorted(answers),
        vec![AppendResult::Ok, AppendResult::SeqConflict]
    );
    assert_eq!(state_of(&rig, &stream).await?, state(1, 3));
    assert_eq!(read_all(&rig, &stream).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn an_append_that_waited_for_the_call_row_finds_the_call_ended_and_writes_nothing()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let stream = channel_call(&rig).await?;
    let watcher = rig.watcher().await?;
    let gate = hold_call_row(&rig, &stream).await?;

    let appended = appending(&rig, &stream, item(1, "abc"));
    until_waiting(&rig, &watcher, "stream_append", 1).await?;
    gate.client
        .batch_execute(&format!(
            "UPDATE \"{}\".calls SET state = 'COMPLETED' WHERE call_id = '{}'; COMMIT",
            rig.schema, stream.call_id
        ))
        .await?;

    assert_eq!(done(appended).await??, AppendResult::Closed);
    assert_eq!(
        state_of(&rig, &stream).await?,
        StreamState {
            call_terminal: true,
            ..state(0, 0)
        }
    );
    assert_eq!(read_all(&rig, &stream).await?, Vec::new());
    Ok(())
}

#[tokio::test]
async fn a_grant_that_waited_for_the_call_row_finds_the_call_ended_and_raises_nothing()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let stream = channel_call(&rig).await?;
    let watcher = rig.watcher().await?;
    let gate = hold_call_row(&rig, &stream).await?;

    let backend = Arc::clone(&rig.backend);
    let granted = {
        let stream = stream.clone();
        tokio::spawn(async move { backend.grant(&stream, 9, 99).await })
    };
    until_waiting(&rig, &watcher, "stream_grant", 1).await?;
    gate.client
        .batch_execute(&format!(
            "UPDATE \"{}\".calls SET state = 'COMPLETED' WHERE call_id = '{}'; COMMIT",
            rig.schema, stream.call_id
        ))
        .await?;

    done(granted).await??;
    assert_eq!(
        state_of(&rig, &stream).await?,
        StreamState {
            call_terminal: true,
            ..state(0, 0)
        }
    );
    Ok(())
}

#[tokio::test]
async fn a_read_and_a_state_pass_a_call_row_another_transaction_holds() -> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let stream = channel_call(&rig).await?;
    rig.backend.append(&stream, item(1, "abc")).await?;
    let gate = hold_call_row(&rig, &stream).await?;

    let backend = Arc::clone(&rig.backend);
    let read = {
        let stream = stream.clone();
        passing(&rig, "stream_read", async move {
            backend.read(&stream, 1, 10).await
        })
        .await??
    };
    let backend = Arc::clone(&rig.backend);
    let reported = {
        let stream = stream.clone();
        passing(&rig, "stream_status", async move {
            backend.stream_state(&stream).await
        })
        .await??
    };
    gate.client.batch_execute("ROLLBACK").await?;

    assert_eq!(read, vec![item(1, "abc")]);
    assert_eq!(reported, state(1, 3));
    Ok(())
}

#[tokio::test]
async fn a_sweep_passes_a_channel_an_append_holds_and_deletes_it_once_it_is_released()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let stream = channel_call(&rig).await?;
    rig.backend.append(&stream, item(1, "abc")).await?;
    rig.backend
        .cancel(
            CallSelector::CallId(stream.call_id),
            CancelRequest {
                reason: "no longer wanted".to_owned(),
                by: "test".to_owned(),
            },
        )
        .await?;
    rig.clock.advance(ONE_MINUTE_AND_A_SECOND)?;
    let gate = rig.gate().await?;
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".streams WHERE call_id = '{}' AND direction = 'up' FOR UPDATE",
            rig.schema, stream.call_id
        ))
        .await?;

    let backend = Arc::clone(&rig.backend);
    let held = passing(&rig, "sweep_streams", async move {
        backend.sweep(SweepKind::Streams, 10).await
    })
    .await??;
    gate.client.batch_execute("ROLLBACK").await?;
    let released = rig.backend.sweep(SweepKind::Streams, 10).await?;

    assert_eq!(
        held, 0,
        "a channel another transaction holds is passed over"
    );
    assert_eq!(released, 1, "and deleted by the next sweep, whole");
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".stream_items",
            rig.schema
        ))
        .await?,
        0
    );
    Ok(())
}

#[tokio::test]
async fn a_put_of_a_key_that_waited_for_an_uncommitted_one_leaves_the_one_that_committed()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let id = DekId::generate();
    let expires_at = rig.clock.now().unix_micros() + 3_600_000_000;
    let dek = WrappedDek {
        dek_id: id.to_string(),
        wrapped_key: vec![2; 8],
        expires_at_unix_us: expires_at,
        ..WrappedDek::default()
    };
    let watcher = rig.watcher().await?;
    let gate = rig.gate().await?;
    gate.client
        .batch_execute(&format!(
            "INSERT INTO \"{}\".deks (dek_id, payload, expires_at) VALUES ('{id}', '\\x', {})",
            rig.schema, expires_at
        ))
        .await?;

    let backend = Arc::clone(&rig.backend);
    let put = tokio::spawn(async move { backend.put_dek(dek).await });
    until_waiting(&rig, &watcher, "put_dek", 1).await?;
    gate.client.batch_execute("COMMIT").await?;

    done(put).await??;
    assert_eq!(
        rig.backend.dek(&id).await?,
        Some(WrappedDek::default()),
        "the key that committed first is kept whole, and the put that waited for it changed nothing"
    );
    Ok(())
}
