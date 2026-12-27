//! The fields of a claimed invocation that come from the call's policy and the claim, not from the request.

use std::time::Duration;
use crate::conformance::samples::SampleDeadline as _;

use ostrel_proto::ostrel::internal::v1::PolicySnapshot;

use super::retrying::claim_one;
use super::samples::{ATTEMPT_LEASE_TTL, later, new_call, op, redelivery_until};
use super::scenarios::{app_error, run};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;
use crate::types::NewCall;

const DECLARED_ERRORS: [&str; 2] = [
    "acme.orders.v1.OutOfStock",
    "acme.orders.v1.PaymentDeclined",
];
const PROGRESS_INTERVAL: Duration = Duration::from_secs(10);
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(20);

#[expect(
    clippy::expect_used,
    reason = "a sample call always has a policy snapshot"
)]
fn call_with(adjust: impl FnOnce(&mut PolicySnapshot)) -> NewCall {
    let mut call = new_call(&op("acme.orders.v1.Orders/Create"), conformance_start());
    let policy = call
        .record
        .policy
        .as_mut()
        .expect("a sample call always has a policy snapshot");
    adjust(policy);
    call
}

pub async fn f206_an_invocation_carries_the_declared_errors_progress_interval_and_tenant_of_its_call<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let running = run(
        &fixture,
        call_with(|policy| {
            policy.errors = DECLARED_ERRORS.map(str::to_owned).to_vec();
            policy.progress_interval_ms = Some(10_000);
        }),
    )
    .await?;

    assert_eq!(
        running.invocation.declared_errors,
        DECLARED_ERRORS.map(str::to_owned).to_vec(),
        "the declared errors keep the policy's order"
    );
    assert_eq!(
        running.invocation.progress_interval,
        Some(PROGRESS_INTERVAL)
    );
    assert_eq!(running.invocation.tenant, "tenant-a");
    Ok(())
}

pub async fn f207_an_invocation_of_a_call_without_them_carries_none_of_them<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let running = run(&fixture, call_with(|_policy| {})).await?;

    assert_eq!(running.invocation.declared_errors, Vec::<String>::new());
    assert_eq!(running.invocation.progress_interval, None);
    assert_eq!(running.invocation.attempt_deadline, None);
    Ok(())
}

pub async fn f208_an_invocation_carries_the_deadline_of_its_attempt_from_its_own_claim<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let first_claim = fixture.clock().advance(Duration::from_secs(3))?;
    let running = run(
        &fixture,
        call_with(|policy| policy.attempt_timeout_ms = Some(20_000)),
    )
    .await?;
    assert_eq!(
        running.invocation.attempt_deadline,
        Some(later(first_claim, ATTEMPT_TIMEOUT)),
        "the first attempt's deadline is its claim and the attempt timeout"
    );

    backend
        .complete(
            &running.attempt(),
            app_error(true),
            redelivery_until(running.call.deadline()),
        )
        .await?;
    let second_claim = fixture.clock().advance(Duration::from_secs(5))?;
    let second = claim_one(backend, &running.responder, "second", ATTEMPT_LEASE_TTL)
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the redelivered attempt is claimed",
        })?;

    assert_eq!(
        second.attempt_deadline,
        Some(later(second_claim, ATTEMPT_TIMEOUT)),
        "the redelivered attempt's deadline counts from its own claim, not the first"
    );
    Ok(())
}

pub async fn f394_an_invocation_says_whether_payload_encryption_applies_to_its_call<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let encrypting = ConformanceFixture::new(factory).await?;
    let sealed = run(
        &encrypting,
        call_with(|policy| policy.encrypt_payloads = true),
    )
    .await?;
    let plain = ConformanceFixture::new(factory).await?;
    let unsealed = run(&plain, call_with(|policy| policy.encrypt_payloads = false)).await?;

    assert!(
        sealed.invocation.encrypt_payloads,
        "the call's policy encrypts its payloads"
    );
    assert!(
        !unsealed.invocation.encrypt_payloads,
        "the call's policy does not"
    );
    Ok(())
}
