//! The attributes of a call's user that the spans show are kept with the call's record as they were admitted: the
//! Backend stores them whole, whatever their kind, and a call admitted without them keeps none. The envelope of
//! them, where the call is sealed, is kept byte for byte.

use ostrel_proto::ostrel::internal::v1::{
    TraceUserAttribute, TraceUserAttributes, trace_user_attribute,
};

use super::retrying::{create, plain_call};
use super::scenarios::record_of;
use super::{BackendFactory, ConformanceError, ConformanceFixture};
use crate::Backend;

fn attribute(name: &str, value: trace_user_attribute::Value) -> TraceUserAttribute {
    TraceUserAttribute {
        name: name.to_owned(),
        value: Some(value),
    }
}

pub async fn f387_the_record_keeps_the_user_attributes_the_spans_show_as_they_were_admitted<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = plain_call(backend).await?;
    let attributes = TraceUserAttributes {
        entries: vec![
            attribute(
                "plan",
                trace_user_attribute::Value::Text("gold — élite".to_owned()),
            ),
            attribute(
                "tags",
                trace_user_attribute::Value::Texts(trace_user_attribute::Texts {
                    items: vec!["a".to_owned(), String::new(), "c d".to_owned()],
                }),
            ),
            attribute("beta", trace_user_attribute::Value::Flag(true)),
            attribute("off", trace_user_attribute::Value::Flag(false)),
            attribute("seats", trace_user_attribute::Value::Number(i64::MIN)),
        ],
    };
    call.record.trace_user_attributes = Some(attributes.clone());
    backend.admit(call.clone()).await?;

    let kept = record_of(backend, &call.call_id).await?.init;
    assert_eq!(
        kept.trace_user_attributes,
        Some(attributes),
        "every kind of value, in the order admitted"
    );

    let sealed = ConformanceFixture::new(factory).await?;
    let envelope: Vec<u8> = (0..=255).collect();
    let mut enveloped = super::samples::new_call(&create(), sealed.backend().now().await?);
    enveloped
        .record
        .sealed_trace_user_attributes
        .clone_from(&envelope);
    sealed.backend().admit(enveloped.clone()).await?;
    let kept = record_of(sealed.backend(), &enveloped.call_id).await?.init;
    assert_eq!(
        (
            kept.sealed_trace_user_attributes,
            kept.trace_user_attributes
        ),
        (envelope, None),
        "the envelope of the attributes is kept byte for byte, and no attributes in the clear"
    );

    let plain = ConformanceFixture::new(factory).await?;
    let without = super::samples::new_call(&create(), plain.backend().now().await?);
    plain.backend().admit(without.clone()).await?;
    assert_eq!(
        record_of(plain.backend(), &without.call_id)
            .await?
            .init
            .trace_user_attributes,
        None,
        "a call admitted with none keeps none"
    );
    Ok(())
}
