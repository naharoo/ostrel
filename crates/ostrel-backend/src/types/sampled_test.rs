use super::*;

fn trace(traceparent: &str) -> TraceContext {
    TraceContext {
        traceparent: traceparent.to_owned(),
        tracestate: String::new(),
        baggage: String::new(),
    }
}

const TRACE: &str = "0af7651916cd43dd8448eb211c80319c";
const PARENT: &str = "b7ad6b7169203331";

fn with_flags(flags: &str) -> TraceContext {
    trace(&format!("00-{TRACE}-{PARENT}-{flags}"))
}

#[test]
fn the_sampled_bit_decides_whatever_the_other_flags_are() {
    for (flags, sampled) in [
        ("00", false),
        ("01", true),
        ("02", false),
        ("03", true),
        ("fe", false),
        ("ff", true),
    ] {
        assert_eq!(
            is_sampled(Some(&with_flags(flags))),
            sampled,
            "flags {flags}"
        );
    }
}

#[test]
fn a_call_with_no_trace_context_is_not_sampled() {
    assert!(!is_sampled(None));
}

#[test]
fn a_traceparent_that_is_not_four_well_formed_fields_is_not_sampled() {
    for text in [
        "",
        "not a traceparent",
        &format!("00-{TRACE}-{PARENT}"),
        &format!("00-{}-{PARENT}-01", TRACE.trim_start_matches('0')),
        &format!("00-{TRACE}-{}-01", PARENT.trim_start_matches('b')),
        &format!("00-{TRACE}-{PARENT}-1"),
        &format!("00-{TRACE}-{PARENT}-001"),
        &format!("00-{TRACE}-{PARENT}-zz"),
    ] {
        assert!(!is_sampled(Some(&trace(text))), "{text:?}");
    }
}

#[test]
fn a_sampled_call_names_the_trace_id_of_its_traceparent_and_another_names_none() {
    assert_eq!(
        sampled_trace_id(Some(&with_flags("01"))),
        Some(TRACE.to_owned())
    );
    assert_eq!(sampled_trace_id(Some(&with_flags("00"))), None);
    assert_eq!(sampled_trace_id(Some(&trace("not a traceparent"))), None);
    assert_eq!(sampled_trace_id(None), None);
}
