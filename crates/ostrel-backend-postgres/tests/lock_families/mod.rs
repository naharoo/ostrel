//! One held-open test for each family of advisory locks the call path takes: the lock is held on a second
//! connection, the transition is seen waiting for it in the server's activity view, and it completes once the
//! lock is released. A transition that did not take the lock ends without waiting, which the test reports.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use crate::admission::call;
use crate::contention::{OP, Rig, done, registration, rig};
use crate::queues::{claiming, queued};
use ostrel_backend::types::{
    Admission, DedupSpec, Made, NewCall, QuotaCheck, WaitAnswer, WaitEntry, quota_key_hash,
};
use ostrel_backend::{Backend, BackendError, BoxError};
use ostrel_values::NodeId;
use tokio::task::JoinHandle;

fn hex(hash: &[u8; 32]) -> String {
    hash.iter().fold(String::new(), |mut text, byte| {
        // Writing to a String cannot fail.
        let _infallible = write!(text, "{byte:02x}");
        text
    })
}

fn rate(name: &str) -> QuotaCheck {
    QuotaCheck::Rate {
        name: name.to_owned(),
        key_hash: quota_key_hash(name, "tenant-a"),
        rate_per_second: 1.0,
        burst: 1,
    }
}

fn slots(name: &str) -> QuotaCheck {
    QuotaCheck::Concurrency {
        name: name.to_owned(),
        key_hash: quota_key_hash(name, "tenant-a"),
        max_in_flight: 5,
    }
}

fn admitting(rig: &Rig, new: NewCall) -> JoinHandle<Result<Admission, BackendError>> {
    let backend = Arc::clone(&rig.backend);
    tokio::spawn(async move { backend.admit(new).await })
}

/// The text a lock of the adapter hashes: the quoted schema, then `.<family>:<name>`.
fn key_text(rig: &Rig, family: &str, name: &str) -> String {
    format!("\"{}\".{family}:{name}", rig.schema)
}

/// Holds the advisory lock of `text` on a second connection, starts `work`, waits until the server shows it
/// waiting in `function`, releases the lock and answers what `work` answered.
async fn waits_for<T: std::fmt::Debug + Send + 'static>(
    rig: &Rig,
    text: &str,
    function: &str,
    start: impl FnOnce() -> JoinHandle<T>,
) -> Result<T, BoxError> {
    let gate = rig.gate().await?;
    let watcher = rig.watcher().await?;
    gate.client
        .batch_execute(&format!(
            "SELECT pg_advisory_xact_lock(hashtextextended('{text}', 0))"
        ))
        .await?;
    let mut work = start();
    let waiting = rig.until_waiting_in(&watcher, function, &mut work).await;
    gate.client.batch_execute("ROLLBACK").await?;
    waiting?;
    done(work).await
}

#[tokio::test]
async fn a_claim_waits_for_the_group_lock_of_each_op_it_serves_and_takes_it_once_released()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let claimer = registration(NodeId::generate())?;
    rig.backend.register(claimer.clone()).await?;

    let outcome = waits_for(
        &rig,
        &key_text(&rig, "group", &format!("{OP}:default")),
        "claim_invocations",
        || {
            let backend = Arc::clone(&rig.backend);
            let request = claiming(&claimer, "claim-1", 1).expect("a claim request");
            tokio::spawn(async move { backend.claim_invocations(request).await })
        },
    )
    .await?;

    assert_eq!(outcome?.invocations.len(), 0);
    Ok(())
}

#[tokio::test]
async fn a_claim_waits_for_the_lock_of_its_claim_id_and_is_the_one_claim_once_released()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let claimer = registration(NodeId::generate())?;
    rig.backend.register(claimer.clone()).await?;

    let outcome = waits_for(
        &rig,
        &key_text(&rig, "claim", "claim-1"),
        "claim_invocations",
        || {
            let backend = Arc::clone(&rig.backend);
            let request = claiming(&claimer, "claim-1", 1).expect("a claim request");
            tokio::spawn(async move { backend.claim_invocations(request).await })
        },
    )
    .await?;

    assert_eq!(outcome?.invocations.len(), 0);
    Ok(())
}

#[tokio::test]
async fn an_admission_waits_for_the_lock_of_its_call_id_and_is_admitted_once_released()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let new = call(None)?;

    let admitted = waits_for(
        &rig,
        &key_text(&rig, "call", &new.call_id.to_string()),
        "admit",
        || admitting(&rig, new.clone()),
    )
    .await?;

    assert_eq!(
        admitted?,
        Admission::Admitted {
            call_id: new.call_id,
            made: Made::New
        }
    );
    Ok(())
}

#[tokio::test]
async fn an_admission_waits_for_the_lock_of_its_dedup_record_and_is_admitted_once_released()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let mut new = call(None)?;
    let spec = DedupSpec::of("client-a", "key-1", [7; 32]);
    let name = format!("{OP}:{}:{}", hex(&spec.scope_hash), hex(&spec.key_hash));
    new.dedup = Some(spec);

    let admitted = waits_for(&rig, &key_text(&rig, "dedup", &name), "admit", || {
        admitting(&rig, new.clone())
    })
    .await?;

    assert_eq!(
        admitted?,
        Admission::Admitted {
            call_id: new.call_id,
            made: Made::New
        }
    );
    Ok(())
}

#[tokio::test]
async fn an_admission_waits_for_the_lock_of_each_kind_of_quota_key_and_is_admitted_once_released()
-> Result<(), BoxError> {
    for (kind, name, quota) in [
        ("rate", "per_tenant", rate("per_tenant")),
        ("slots", "in_flight", slots("in_flight")),
    ] {
        let rig = rig(Duration::from_secs(60)).await?;
        let mut new = call(None)?;
        let key = hex(&quota_key_hash(name, "tenant-a"));
        new.quotas = vec![quota];

        let admitted = waits_for(
            &rig,
            &key_text(&rig, "quota", &format!("{kind}:{key}")),
            "admit",
            || admitting(&rig, new.clone()),
        )
        .await?;

        assert_eq!(
            admitted?,
            Admission::Admitted {
                call_id: new.call_id,
                made: Made::New
            },
            "{kind}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn quota_keys_are_locked_in_the_order_of_their_hashes_whatever_order_the_call_lists_them_in()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let mut keyed = Vec::new();
    for name in ["per_tenant", "per_client"] {
        let quota = rate(name);
        let text = key_text(
            &rig,
            "quota",
            &format!("rate:{}", hex(&quota_key_hash(name, "tenant-a"))),
        );
        let hash: i64 = rig
            .count(&format!("SELECT hashtextextended('{text}', 0)"))
            .await?;
        keyed.push((hash, text, quota));
    }
    keyed.sort_by_key(|(hash, _text, _quota)| *hash);
    let [(_, first_text, first_quota), (_, last_text, last_quota)] =
        <[_; 2]>::try_from(keyed).map_err(|_other| "two quotas")?;
    let mut new = call(None)?;
    new.quotas = vec![last_quota, first_quota];
    let holder = rig.gate().await?;
    let probe = rig.gate().await?;
    let watcher = rig.watcher().await?;
    holder
        .client
        .batch_execute(&format!(
            "SELECT pg_advisory_xact_lock(hashtextextended('{first_text}', 0))"
        ))
        .await?;
    let mut admitting = admitting(&rig, new.clone());
    let waiting = rig
        .until_waiting_in(&watcher, "admit", &mut admitting)
        .await;

    let rows = probe
        .client
        .query_typed(
            &format!("SELECT pg_try_advisory_xact_lock(hashtextextended('{last_text}', 0))"),
            &[],
        )
        .await?;
    let last_was_free = rows.first().ok_or("no row")?.get::<_, bool>(0);
    holder.client.batch_execute("ROLLBACK").await?;
    probe.client.batch_execute("ROLLBACK").await?;
    waiting?;
    let admitted = done(admitting).await??;

    assert!(
        last_was_free,
        "the admission held the lock of the later hash while it waited for the earlier one"
    );
    assert_eq!(
        admitted,
        Admission::Admitted {
            call_id: new.call_id,
            made: Made::New
        }
    );
    Ok(())
}

/// Calls the purge of a call on its own connection, which the task keeps until the purge ended.
async fn purging(rig: &Rig, call_id: &str) -> Result<JoinHandle<Result<(), BoxError>>, BoxError> {
    let statement = format!("SELECT \"{}\".purge_call('{call_id}')", rig.schema);
    let session = rig.connection().await?;
    Ok(tokio::spawn(async move {
        session.client.batch_execute(&statement).await?;
        Ok(())
    }))
}

#[tokio::test]
async fn a_purge_waits_for_the_invocation_a_claim_holds_before_it_touches_any_entry_of_the_call()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let call_id = queued(&rig, 1).await?;
    let gate = rig.gate().await?;
    let watcher = rig.watcher().await?;
    gate.client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".invocations WHERE call_id = '{call_id}' FOR UPDATE",
            rig.schema
        ))
        .await?;

    let mut purge = purging(&rig, &call_id.to_string()).await?;
    let waiting = rig
        .until_waiting_in(&watcher, "purge_call", &mut purge)
        .await;
    let entry_is_free = watcher
        .client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".expiry WHERE kind = 'Queue' AND starts_with(subject, '{call_id}|') \
             FOR UPDATE NOWAIT",
            rig.schema
        ))
        .await;
    gate.client.batch_execute("ROLLBACK").await?;
    waiting?;
    done(purge).await??;

    entry_is_free?;
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".expiry WHERE starts_with(subject, '{call_id}|')",
            rig.schema
        ))
        .await?,
        0
    );
    Ok(())
}

#[tokio::test]
async fn a_purge_removes_the_stop_grace_entry_of_an_attempt_of_the_call() -> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let call_id = queued(&rig, 1).await?;
    let gate = rig.connection().await?;
    gate.client
        .batch_execute(&format!(
            "INSERT INTO \"{}\".expiry (kind, subject, due_at) VALUES ('StopGrace', '{call_id}||1', 1)",
            rig.schema
        ))
        .await?;

    done(purging(&rig, &call_id.to_string()).await?).await??;

    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".expiry WHERE kind = 'StopGrace'",
            rig.schema
        ))
        .await?,
        0
    );
    Ok(())
}

#[tokio::test]
async fn a_batch_of_waits_takes_its_call_rows_in_the_order_of_their_ids_whatever_the_order_it_was_sent_in()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let mut calls = vec![call(None)?, call(None)?];
    calls.sort_by_key(|new| new.call_id.to_string());
    for new in &calls {
        rig.backend.admit(new.clone()).await?;
    }
    let [low, high] = <[_; 2]>::try_from(calls).map_err(|_other| "two calls")?;
    let entry = |new: &NewCall| WaitEntry {
        call: new.call_id,
        until: new.deadline,
        recheck_at: None,
    };
    let sent = [entry(&high), entry(&low)];
    let holder = rig.gate().await?;
    let probe = rig.gate().await?;
    let watcher = rig.watcher().await?;
    holder
        .client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".calls WHERE call_id = '{}' FOR UPDATE",
            rig.schema, high.call_id
        ))
        .await?;
    let mut waiting = {
        let backend = Arc::clone(&rig.backend);
        tokio::spawn(async move { backend.wait(&sent).await })
    };
    let blocked = rig
        .until_waiting_in(&watcher, "wait_calls", &mut waiting)
        .await;

    let low_was_locked = probe
        .client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".calls WHERE call_id = '{}' FOR UPDATE NOWAIT",
            rig.schema, low.call_id
        ))
        .await
        .is_err();
    holder.client.batch_execute("ROLLBACK").await?;
    probe.client.batch_execute("ROLLBACK").await?;
    blocked?;
    let answers = done(waiting).await??;

    assert!(
        low_was_locked,
        "the batch locked the lower id first although it was sent second, and waited for the higher one"
    );
    assert_eq!(answers.len(), 2);
    assert!(
        answers
            .iter()
            .all(|answer| matches!(answer, WaitAnswer::Applied(_)))
    );
    Ok(())
}

#[tokio::test]
async fn a_batch_of_waits_locks_only_the_rows_that_were_there_when_it_took_its_locks()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(60)).await?;
    let mut calls = vec![call(None)?, call(None)?];
    calls.sort_by_key(|new| new.call_id.to_string());
    let [low, high] = <[_; 2]>::try_from(calls).map_err(|_other| "two calls")?;
    rig.backend.admit(low.clone()).await?;
    let entry = |new: &NewCall| WaitEntry {
        call: new.call_id,
        until: new.deadline,
        recheck_at: None,
    };
    let sent = [entry(&low), entry(&high)];
    let holder = rig.gate().await?;
    let watcher = rig.watcher().await?;
    holder
        .client
        .batch_execute(&format!(
            "SELECT 1 FROM \"{}\".calls WHERE call_id = '{}' FOR UPDATE",
            rig.schema, low.call_id
        ))
        .await?;
    let mut waiting = {
        let backend = Arc::clone(&rig.backend);
        tokio::spawn(async move { backend.wait(&sent).await })
    };
    let blocked = rig
        .until_waiting_in(&watcher, "wait_calls", &mut waiting)
        .await;
    rig.backend.admit(high.clone()).await?;
    holder.client.batch_execute("ROLLBACK").await?;
    blocked?;

    let answers = done(waiting).await??;

    assert_eq!(answers.len(), 2);
    assert!(
        matches!(answers[0], WaitAnswer::Applied(_)),
        "{:?}",
        answers[0]
    );
    assert!(
        matches!(answers[1], WaitAnswer::Stale { state: None }),
        "a call that was admitted while the batch waited for its locks is not one the batch locked, so the batch does not wait for it in the order it was sent: {:?}",
        answers[1]
    );
    Ok(())
}
