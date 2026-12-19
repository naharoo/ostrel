use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::Ts;
use prost_types::value::Kind;
use prost_types::{Struct, Value};

use super::samples::{cursor, first_page, later};
use super::{
    BackendFactory, CONFORMANCE_RETENTION, ConformanceError, ConformanceFixture, FaultyBackend,
    conformance_start,
};
use crate::types::{
    AUDIT_FUTURE_BOUND, AUDIT_SCAN_BUDGET, AuditEvent, AuditFilter, Page, SweepKind, audit_event,
};
use crate::{Backend, BackendError};

const STEP: Duration = Duration::from_secs(1);

fn retention() -> Duration {
    CONFORMANCE_RETENTION.audit
}

fn limit(items: u32) -> NonZeroU32 {
    NonZeroU32::new(items).unwrap_or(NonZeroU32::MIN)
}

fn event(id: &str, action: &str, at: Ts) -> AuditEvent {
    AuditEvent {
        id: id.to_owned(),
        at_unix_us: at.unix_micros(),
        actor: Some(audit_event::Actor {
            surface: "control".to_owned(),
            subject: "alice".to_owned(),
            client_id: "ostrel-cli".to_owned(),
            ip: "10.0.0.7".to_owned(),
        }),
        action: action.to_owned(),
        target: "acme.orders.v1".to_owned(),
        details: Some(Struct {
            fields: BTreeMap::from([(
                "revision".to_owned(),
                Value {
                    kind: Some(Kind::NumberValue(3.0)),
                },
            )]),
        }),
        outcome: "allowed".to_owned(),
        trace_id: "4bf92f3577b34da6a3ce929d0e0e4736".to_owned(),
    }
}

fn ids(events: &[AuditEvent]) -> Vec<&str> {
    events.iter().map(|event| event.id.as_str()).collect()
}

async fn all<B: Backend>(
    backend: &FaultyBackend<B>,
    filter: AuditFilter,
) -> Result<Vec<AuditEvent>, ConformanceError> {
    let page = backend.audit(filter, first_page(limit(100))).await?;
    assert_eq!(page.next, None, "a hundred events fit one page");
    Ok(page.items)
}

pub async fn f70_appended_audit_events_are_listed_newest_first_with_every_field<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();

    assert_eq!(
        all(backend, AuditFilter::default()).await?,
        Vec::new(),
        "a new Backend holds no audit event"
    );

    let first = event("a1", "contract.pushed", conformance_start());
    backend.append_audit(first.clone()).await?;
    let second = event("a2", "control.denied", fixture.clock().advance(STEP)?);
    backend.append_audit(second.clone()).await?;
    let third = event("a3", "node.started", fixture.clock().advance(STEP)?);
    backend.append_audit(third.clone()).await?;

    assert_eq!(
        all(backend, AuditFilter::default()).await?,
        vec![third, second, first],
        "the newest appended event comes first, and every field is returned as it was appended"
    );
    Ok(())
}

pub async fn f359_an_audit_listing_by_action_returns_only_that_action<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    for (id, action) in [
        ("a1", "contract.pushed"),
        ("a2", "control.denied"),
        ("a3", "contract.pushed"),
    ] {
        backend
            .append_audit(event(id, action, fixture.clock().advance(STEP)?))
            .await?;
    }

    let pushed = |action: &str| AuditFilter {
        action: Some(action.to_owned()),
        since: None,
    };
    assert_eq!(
        ids(&all(backend, pushed("contract.pushed")).await?),
        vec!["a3", "a1"],
        "an action matches exactly, newest first"
    );
    assert_eq!(
        ids(&all(backend, pushed("control.denied")).await?),
        vec!["a2"]
    );
    assert_eq!(
        all(backend, pushed("contract")).await?,
        Vec::new(),
        "a prefix of an action is not the action"
    );
    assert_eq!(
        all(backend, pushed("call.cancelled")).await?,
        Vec::new(),
        "an action nothing raised lists nothing"
    );
    Ok(())
}

pub async fn f360_an_audit_listing_since_a_time_includes_that_time_and_nothing_before<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let first_at = conformance_start();
    let second_at = fixture.clock().advance(STEP)?;
    let third_at = fixture.clock().advance(STEP)?;
    for (id, at) in [("a1", first_at), ("a2", second_at), ("a3", third_at)] {
        backend
            .append_audit(event(id, "contract.pushed", at))
            .await?;
    }

    let since = |at: Ts| AuditFilter {
        action: None,
        since: Some(at),
    };
    let one_micro_later = |at: Ts| later(at, Duration::from_micros(1));
    assert_eq!(
        ids(&all(backend, since(second_at)).await?),
        vec!["a3", "a2"],
        "an event at the time itself is listed"
    );
    assert_eq!(
        ids(&all(backend, since(one_micro_later(second_at))).await?),
        vec!["a3"],
        "an event one microsecond before the time is not"
    );
    assert_eq!(
        all(backend, since(one_micro_later(third_at))).await?,
        Vec::new(),
        "a time after every event lists nothing"
    );
    assert_eq!(
        ids(&all(backend, since(first_at)).await?),
        vec!["a3", "a2", "a1"]
    );
    Ok(())
}

pub async fn f361_an_audit_cursor_holds_across_an_append_and_the_last_page_has_no_next<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    for id in ["a1", "a2", "a3", "a4", "a5"] {
        backend
            .append_audit(event(id, "contract.pushed", fixture.clock().advance(STEP)?))
            .await?;
    }

    let first = backend
        .audit(AuditFilter::default(), first_page(limit(2)))
        .await?;
    assert_eq!(ids(&first.items), vec!["a5", "a4"]);
    let after_first = first.next.ok_or(ConformanceError::Setup {
        what: "a first page of two of five has a next",
    })?;

    backend
        .append_audit(event(
            "a6",
            "contract.pushed",
            fixture.clock().advance(STEP)?,
        ))
        .await?;
    let second = backend
        .audit(
            AuditFilter::default(),
            Page {
                after: Some(after_first),
                limit: limit(2),
            },
        )
        .await?;
    assert_eq!(
        ids(&second.items),
        vec!["a3", "a2"],
        "an event appended between two pages is neither repeated nor skipped on the pages that follow"
    );
    let after_second = second.next.ok_or(ConformanceError::Setup {
        what: "a second page of two of five has a next",
    })?;
    let third = backend
        .audit(
            AuditFilter::default(),
            Page {
                after: Some(after_second),
                limit: limit(2),
            },
        )
        .await?;
    assert_eq!(ids(&third.items), vec!["a1"]);
    assert_eq!(
        third.next, None,
        "the page that holds the oldest event has no next"
    );

    let again = backend
        .audit(AuditFilter::default(), first_page(limit(2)))
        .await?;
    assert_eq!(
        ids(&again.items),
        vec!["a6", "a5"],
        "a listing from the start sees the appended event first"
    );

    let exactly = backend
        .audit(AuditFilter::default(), first_page(limit(6)))
        .await?;
    assert_eq!(exactly.items.len(), 6);
    assert_eq!(
        exactly.next, None,
        "a page that holds exactly what is left has no next"
    );
    Ok(())
}

pub async fn f362_an_audit_cursor_that_was_not_handed_out_is_invalid<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    backend
        .append_audit(event("a1", "contract.pushed", conformance_start()))
        .await?;

    let rejected = backend
        .audit(
            AuditFilter::default(),
            Page {
                after: Some(cursor("not-an-audit-cursor")),
                limit: limit(10),
            },
        )
        .await;

    assert!(
        matches!(rejected, Err(BackendError::Invalid { .. })),
        "a cursor the Backend did not hand out is invalid: {rejected:?}"
    );
    Ok(())
}

pub async fn f363_an_audit_event_is_absent_once_its_retention_has_passed_without_a_sweep<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let appended = event("a1", "contract.pushed", conformance_start());
    backend.append_audit(appended.clone()).await?;

    fixture
        .clock()
        .advance(retention().saturating_sub(Duration::from_micros(1)))?;
    assert_eq!(
        all(backend, AuditFilter::default()).await?,
        vec![appended],
        "an event is listed until the last microsecond before its retention ends"
    );

    fixture.clock().advance(Duration::from_micros(1))?;
    assert_eq!(
        all(backend, AuditFilter::default()).await?,
        Vec::new(),
        "an event whose retention ends now is absent, without a sweep"
    );
    Ok(())
}

pub async fn f364_the_audit_sweep_deletes_only_expired_events_up_to_its_batch<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let minute = Duration::from_secs(60);
    let first_at = conformance_start();
    let second_at = fixture.clock().advance(minute)?;
    let third_at = fixture.clock().advance(minute)?;
    for (id, at) in [("a1", first_at), ("a2", second_at), ("a3", third_at)] {
        backend
            .append_audit(event(id, "contract.pushed", at))
            .await?;
    }
    fixture
        .clock()
        .advance(retention().saturating_sub(Duration::from_secs(30)))?;

    assert_eq!(
        backend.sweep(SweepKind::Calls, 10).await?,
        0,
        "a sweep of another kind deletes no audit event"
    );
    assert_eq!(
        backend.sweep(SweepKind::Audit, 1).await?,
        1,
        "a sweep deletes no more than its batch"
    );
    assert_eq!(
        backend.sweep(SweepKind::Audit, 10).await?,
        1,
        "a sweep deletes the expired events that are left and not the one still kept"
    );
    assert_eq!(
        backend.sweep(SweepKind::Audit, 10).await?,
        0,
        "a sweep that finds nothing expired deletes nothing"
    );
    assert_eq!(
        ids(&all(backend, AuditFilter::default()).await?),
        vec!["a3"]
    );
    Ok(())
}

pub async fn f365_an_audit_append_deletes_what_retention_has_expired<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    backend
        .append_audit(event("a1", "contract.pushed", conformance_start()))
        .await?;
    let now = fixture.clock().advance(retention() + STEP)?;
    backend
        .append_audit(event("a2", "contract.pushed", now))
        .await?;

    assert_eq!(
        backend.sweep(SweepKind::Audit, 10).await?,
        0,
        "the append already deleted the event whose retention had ended"
    );
    assert_eq!(
        ids(&all(backend, AuditFilter::default()).await?),
        vec!["a2"]
    );
    Ok(())
}

pub async fn f367_an_audit_event_without_an_id_or_an_action_is_refused_and_nothing_is_kept<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let at = conformance_start();

    let without_id = backend.append_audit(event("", "contract.pushed", at)).await;
    let without_action = backend.append_audit(event("a1", "", at)).await;
    let before_the_epoch = backend
        .append_audit(AuditEvent {
            at_unix_us: -1,
            ..event("a2", "contract.pushed", at)
        })
        .await;

    assert!(
        matches!(without_id, Err(BackendError::Invalid { .. })),
        "an event without an id is invalid: {without_id:?}"
    );
    assert!(
        matches!(without_action, Err(BackendError::Invalid { .. })),
        "an event without an action is invalid: {without_action:?}"
    );
    assert!(
        matches!(before_the_epoch, Err(BackendError::Invalid { .. })),
        "an event dated before the Unix epoch is invalid: {before_the_epoch:?}"
    );
    assert_eq!(
        all(backend, AuditFilter::default()).await?,
        Vec::new(),
        "a refused event is not kept"
    );
    Ok(())
}

pub async fn f369_audit_events_are_listed_in_the_order_they_were_appended_whatever_time_they_carry<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let early = conformance_start();
    let late = fixture.clock().advance(STEP)?;
    backend
        .append_audit(event("a1", "contract.pushed", late))
        .await?;
    backend
        .append_audit(event("a2", "contract.pushed", early))
        .await?;
    backend
        .append_audit(event("a3", "contract.pushed", late))
        .await?;

    assert_eq!(
        ids(&all(backend, AuditFilter::default()).await?),
        vec!["a3", "a2", "a1"],
        "a later append that carries an earlier time is listed by its append, not by its time"
    );
    let since = AuditFilter {
        action: None,
        since: Some(late),
    };
    assert_eq!(
        ids(&all(backend, since).await?),
        vec!["a3", "a1"],
        "a time filter reads the time an event carries, wherever it sits in the order"
    );
    Ok(())
}

pub async fn f370_an_audit_event_dated_beyond_the_bound_past_backend_time_is_refused<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let now = conformance_start();
    let at_the_bound = later(now, AUDIT_FUTURE_BOUND);
    let beyond_the_bound = later(at_the_bound, Duration::from_micros(1));

    backend
        .append_audit(event("a1", "contract.pushed", at_the_bound))
        .await?;
    let refused = backend
        .append_audit(event("a2", "contract.pushed", beyond_the_bound))
        .await;

    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "an event dated beyond the bound past Backend time is invalid: {refused:?}"
    );
    assert_eq!(
        ids(&all(backend, AuditFilter::default()).await?),
        vec!["a1"],
        "the event at the bound is kept and the one beyond it is not"
    );
    Ok(())
}

pub async fn f371_an_audit_listing_examines_a_bounded_number_of_entries_and_hands_out_a_cursor_to_go_on<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    backend
        .append_audit(event("rare", "contract.pushed_forced", conformance_start()))
        .await?;
    let common = AUDIT_SCAN_BUDGET * 2 + 50;
    let at = conformance_start();
    for number in 0..common {
        backend
            .append_audit(event(&format!("c{number}"), "control.denied", at))
            .await?;
    }

    let rare = AuditFilter {
        action: Some("contract.pushed_forced".to_owned()),
        since: None,
    };
    let first = backend.audit(rare.clone(), first_page(limit(10))).await?;
    assert_eq!(
        first.items,
        Vec::new(),
        "the newest entries are not the action asked for, and a call looks no further than its budget"
    );
    let after_first = first.next.ok_or(ConformanceError::Setup {
        what: "a call that stopped at its budget hands out a cursor",
    })?;
    let second = backend
        .audit(
            rare.clone(),
            Page {
                after: Some(after_first),
                limit: limit(10),
            },
        )
        .await?;
    assert_eq!(second.items, Vec::new());
    let after_second = second.next.ok_or(ConformanceError::Setup {
        what: "a second call that stopped at its budget hands out a cursor",
    })?;
    let third = backend
        .audit(
            rare,
            Page {
                after: Some(after_second),
                limit: limit(10),
            },
        )
        .await?;
    assert_eq!(
        ids(&third.items),
        vec!["rare"],
        "the cursor goes on from where the last call stopped, and no entry is skipped"
    );
    assert_eq!(
        third.next, None,
        "a call that reaches the oldest entry has no next"
    );
    Ok(())
}

pub async fn f374_an_audit_event_dated_past_backend_time_is_kept_until_its_own_time_has_passed_retention<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let appended_at = conformance_start();
    let ahead = later(appended_at, AUDIT_FUTURE_BOUND);
    backend
        .append_audit(event("ahead", "contract.pushed", ahead))
        .await?;
    for number in 0..AUDIT_SCAN_BUDGET * 4 {
        backend
            .append_audit(event(&format!("f{number}"), "control.denied", appended_at))
            .await?;
    }

    let now = fixture.clock().advance(retention() + STEP)?;
    backend
        .append_audit(event("last", "contract.pushed", now))
        .await?;

    let filter = AuditFilter {
        action: Some("contract.pushed".to_owned()),
        since: None,
    };
    let mut kept = Vec::new();
    let mut after = None;
    for _page in 0..10 {
        let page = backend
            .audit(
                filter.clone(),
                Page {
                    after: after.take(),
                    limit: limit(10),
                },
            )
            .await?;
        kept.extend(page.items);
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    assert_eq!(
        ids(&kept),
        vec!["last", "ahead"],
        "the event dated ahead of Backend time is within its retention until its own time has passed it"
    );
    Ok(())
}

pub async fn f375_an_audit_listing_does_not_examine_entries_appended_before_the_oldest_it_could_return<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    for number in 0..AUDIT_SCAN_BUDGET + 50 {
        backend
            .append_audit(event(
                &format!("old{number}"),
                "control.denied",
                conformance_start(),
            ))
            .await?;
    }
    let now = fixture.clock().advance(AUDIT_FUTURE_BOUND * 2)?;
    backend
        .append_audit(event("new", "contract.pushed", now))
        .await?;

    let page = backend
        .audit(
            AuditFilter {
                action: None,
                since: Some(now),
            },
            first_page(limit(10)),
        )
        .await?;

    assert_eq!(ids(&page.items), vec!["new"]);
    assert_eq!(
        page.next, None,
        "entries appended more than the future bound before `since` cannot match, so they are not examined and not counted against the budget"
    );
    Ok(())
}
