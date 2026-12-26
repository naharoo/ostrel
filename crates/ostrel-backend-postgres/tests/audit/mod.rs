//! The audit retention at a real server, around the append: what an append deletes is bounded, so the audit
//! log stays writable whatever backlog built up, and what a listing returns survives a database clock that
//! stepped back between appends.

use std::num::NonZeroU32;
use std::time::Duration;

use crate::support::{self, NEWEST, Running, Variant};
use ostrel_backend::types::{AuditEvent, AuditFilter, Page};
use ostrel_backend::{Backend, BoxError, LAYOUT_VERSION};
use ostrel_backend_postgres::PostgresBackend;

/// Far more expired events than one append may delete: deleting them all in the append's own transaction
/// takes well over the command timeout, which is how the unbounded delete is told from the bounded one.
const EXPIRED_BACKLOG: i64 = 3_000_000;

/// The command timeout of the backend under test, the default; the appends of these tests do a bounded sliver
/// of work against it, and only an append that deletes without a bound can reach it.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);

fn event(id: &str, action: &str, at_unix_us: i64) -> AuditEvent {
    AuditEvent {
        id: id.to_owned(),
        action: action.to_owned(),
        at_unix_us,
        ..AuditEvent::default()
    }
}

fn first_page(limit: u32) -> Result<Page, BoxError> {
    Ok(Page {
        after: None,
        limit: NonZeroU32::new(limit).ok_or("a page needs a limit")?,
    })
}

fn ids(items: &[AuditEvent]) -> Vec<&str> {
    items.iter().map(|item| item.id.as_str()).collect()
}

async fn migrated(running: &Running, schema: &str) -> Result<PostgresBackend, BoxError> {
    let settings = running.settings_within(schema, COMMAND_TIMEOUT)?;
    let backend = PostgresBackend::connect(settings).await?;
    backend.migrate(LAYOUT_VERSION).await?;
    Ok(backend)
}

/// Inserts an audit row exactly as an append under a database clock that later stepped back leaves it: its
/// `appended_ms` lies ahead of the server's present millisecond.
async fn seeded(
    url: &str,
    schema: &str,
    appended_ms: i64,
    event: &AuditEvent,
) -> Result<(), BoxError> {
    use prost::Message as _;
    let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await?;
    let driver = tokio::spawn(connection);
    let done = client
        .execute(
            &format!(
                "INSERT INTO {schema}.audit (appended_ms, at_us, action, payload) VALUES ($1, $2, $3, $4)"
            ),
            &[
                &appended_ms,
                &event.at_unix_us,
                &event.action,
                &event.encode_to_vec(),
            ],
        )
        .await;
    drop(client);
    drop(driver.await);
    done?;
    Ok(())
}

#[tokio::test]
async fn a_listing_returns_the_event_appended_before_the_database_clock_stepped_back()
-> Result<(), BoxError> {
    let running = support::start(Variant::Plain, NEWEST).await?;
    let schema = format!("audit_{}", uuid::Uuid::now_v7().simple());
    let backend = migrated(&running, &schema).await?;
    let now = backend.now().await?.unix_micros();
    let early = event("early", "contract.pushed", now);
    seeded(running.admin_url(), &schema, now / 1000 + 3_600_000, &early).await?;

    backend
        .append_audit(event("late", "contract.pushed", now))
        .await?;

    let listed = backend
        .audit(AuditFilter::default(), first_page(10)?)
        .await?;
    assert_eq!(ids(&listed.items), ["late", "early"]);
    Ok(())
}

#[tokio::test]
async fn an_append_against_a_large_expired_backlog_stays_within_the_command_timeout_and_appends()
-> Result<(), BoxError> {
    let running = support::start(Variant::Plain, NEWEST).await?;
    let schema = format!("audit_{}", uuid::Uuid::now_v7().simple());
    let backend = migrated(&running, &schema).await?;
    support::administer(
        running.admin_url(),
        &format!(
            "INSERT INTO {schema}.audit (appended_ms, at_us, action, payload) \
             SELECT 0, 0, 'expired', ''::bytea FROM generate_series(1, {EXPIRED_BACKLOG})"
        ),
    )
    .await?;
    let now = backend.now().await?.unix_micros();

    backend
        .append_audit(event("kept", "contract.pushed", now))
        .await?;

    let listed = backend
        .audit(AuditFilter::default(), first_page(10)?)
        .await?;
    assert_eq!(ids(&listed.items), ["kept"]);
    Ok(())
}
