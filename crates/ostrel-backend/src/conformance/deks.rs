use std::collections::HashMap;
use std::time::Duration;

use ostrel_proto::identifiers::DekId;

use super::dedup::concurrently;
use super::{BackendFactory, ConformanceError, ConformanceFixture};
use crate::types::{KeyProviderKind, Ts, WrappedDek};
use crate::{Backend, BackendError};

const LIFETIME: Duration = Duration::from_secs(3_600);
const MICRO: Duration = Duration::from_micros(1);

async fn wrapped(
    backend: &impl Backend,
    wrapped_key: u8,
    lifetime: Duration,
) -> Result<WrappedDek, ConformanceError> {
    let now = backend.now().await?;
    let expires_at = crate::instant_after(now, lifetime).ok_or(ConformanceError::Setup {
        what: "a DEK expiry within Backend time",
    })?;
    Ok(WrappedDek {
        dek_id: DekId::generate().to_string(),
        provider: KeyProviderKind::AwsKms as i32,
        master_key_id: "arn:aws:kms:eu-west-1:123456789012:key/abc".to_owned(),
        wrapped_key: vec![wrapped_key; 48],
        encryption_context: HashMap::from([("ostrel:cluster".to_owned(), "prod".to_owned())]),
        tenant: "acme".to_owned(),
        op: "acme.orders.v1/Create".to_owned(),
        created_at_unix_us: now.unix_micros(),
        expires_at_unix_us: expires_at.unix_micros(),
    })
}

fn id_of(dek: &WrappedDek) -> Result<DekId, ConformanceError> {
    dek.dek_id
        .parse()
        .map_err(|_malformed| ConformanceError::Setup {
            what: "a DEK id that parses",
        })
}

pub async fn f69_a_stored_dek_is_returned_with_every_field_and_another_id_is_not<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let dek = wrapped(backend, 1, LIFETIME).await?;
    let other = wrapped(backend, 2, LIFETIME).await?;

    backend.put_dek(dek.clone()).await?;

    assert_eq!(
        backend.dek(&id_of(&dek)?).await?,
        Some(dek.clone()),
        "every field comes back as stored"
    );
    assert_eq!(
        backend.dek(&id_of(&other)?).await?,
        None,
        "an id that was never stored is absent"
    );
    Ok(())
}

pub async fn f69_a_second_put_of_a_dek_id_is_accepted_and_keeps_the_first<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let first = wrapped(backend, 1, LIFETIME).await?;
    let resent = first.clone();
    let rival = WrappedDek {
        wrapped_key: vec![9; 48],
        master_key_id: "another-key".to_owned(),
        ..first.clone()
    };

    backend.put_dek(first.clone()).await?;
    backend.put_dek(resent).await?;
    backend.put_dek(rival).await?;

    assert_eq!(
        backend.dek(&id_of(&first)?).await?,
        Some(first),
        "a repeat is idempotent and a different wrap under the same id does not replace the stored one"
    );
    Ok(())
}

pub async fn f69_two_puts_of_one_dek_id_at_once_keep_exactly_one_of_them<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let one = wrapped(backend, 1, LIFETIME).await?;
    let other = WrappedDek {
        wrapped_key: vec![2; 48],
        ..one.clone()
    };

    let answers = concurrently(vec![
        backend.put_dek(one.clone()),
        backend.put_dek(other.clone()),
    ])
    .await;

    for answer in answers {
        answer?;
    }
    let kept = backend.dek(&id_of(&one)?).await?;
    assert!(
        kept == Some(one) || kept == Some(other),
        "one of the two is kept whole: {kept:?}"
    );
    assert_eq!(
        backend.dek(&id_of_kept(&kept)?).await?,
        kept,
        "and it stays the one kept"
    );
    Ok(())
}

fn id_of_kept(kept: &Option<WrappedDek>) -> Result<DekId, ConformanceError> {
    kept.as_ref()
        .ok_or(ConformanceError::Setup {
            what: "a DEK that was kept",
        })
        .and_then(id_of)
}

pub async fn f69_a_dek_is_kept_until_its_expiry_on_backend_time_and_gone_from_it<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let dek = wrapped(backend, 1, LIFETIME).await?;
    let id = id_of(&dek)?;
    backend.put_dek(dek.clone()).await?;

    fixture.clock().advance(LIFETIME.saturating_sub(MICRO))?;
    assert_eq!(
        backend.dek(&id).await?,
        Some(dek),
        "a microsecond before its expiry the DEK is still kept"
    );
    fixture.clock().advance(MICRO)?;
    assert_eq!(backend.dek(&id).await?, None, "at its expiry it is gone");
    Ok(())
}

pub async fn f69_a_dek_without_an_id_or_with_an_expiry_not_after_backend_time_is_refused_and_nothing_is_kept<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let valid = wrapped(backend, 1, LIFETIME).await?;
    let now: Ts = backend.now().await?;
    let nameless = WrappedDek {
        dek_id: String::new(),
        ..valid.clone()
    };
    let not_an_id = WrappedDek {
        dek_id: "not-a-dek-id".to_owned(),
        ..valid.clone()
    };
    let expiring_now = WrappedDek {
        expires_at_unix_us: now.unix_micros(),
        ..valid.clone()
    };
    let expired = WrappedDek {
        expires_at_unix_us: now.unix_micros().saturating_sub(1),
        ..valid
    };

    for refused in [nameless, not_an_id, expiring_now.clone(), expired.clone()] {
        let error = backend.put_dek(refused.clone()).await.expect_err("refused");
        assert!(
            matches!(error, BackendError::Invalid { .. }),
            "{refused:?} gave {error:?}"
        );
    }

    assert_eq!(backend.dek(&id_of(&expiring_now)?).await?, None);
    assert_eq!(backend.dek(&id_of(&expired)?).await?, None);
    Ok(())
}
