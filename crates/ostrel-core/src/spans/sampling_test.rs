use super::*;

fn trace_with_low_half(low: [u8; 8]) -> TraceId {
    let mut bytes = String::from("00-4bf92f3577b34da6");
    for byte in low {
        bytes.push_str(&format!("{byte:02x}"));
    }
    bytes.push_str("-00f067aa0ba902b7-01");
    TraceId::from_traceparent(&bytes).expect("the test trace id is valid")
}

fn ratio(ratio: f64) -> SampleRatio {
    SampleRatio::try_from(ratio).expect("the test ratio is valid")
}

#[test]
fn a_ratio_outside_zero_to_one_or_not_a_number_is_refused() {
    for bad in [-0.1, 1.000_001, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            SampleRatio::try_from(bad).map_err(|error| error.to_string()),
            Err(format!("a sample ratio is a number from 0 to 1, not {bad}")),
        );
    }
}

#[test]
fn the_limits_zero_and_one_are_ratios() {
    assert!(SampleRatio::try_from(0.0).is_ok());
    assert!(SampleRatio::try_from(1.0).is_ok());
}

#[test]
fn a_ratio_of_one_samples_every_trace_and_a_ratio_of_zero_none() {
    for low in [[0; 8], [0xff; 8]] {
        let trace = trace_with_low_half(low);
        assert!(ratio(1.0).samples(trace), "{low:?}");
        assert!(!ratio(0.0).samples(trace), "{low:?}");
    }
}

#[test]
fn a_trace_is_sampled_when_the_high_bits_of_its_low_half_fall_below_the_ratio() {
    let below = trace_with_low_half([0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
    let at = trace_with_low_half([0x80, 0, 0, 0, 0, 0, 0, 0]);
    assert!(ratio(0.5).samples(below));
    assert!(!ratio(0.5).samples(at));
}

#[test]
fn the_answer_depends_on_the_trace_only_so_two_nodes_agree() {
    let trace = trace_with_low_half([0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0]);
    let first = ratio(0.3);
    let second = ratio(0.3);
    assert_eq!(first.samples(trace), second.samples(trace));
    assert!(first.samples(trace), "0x12345678 / 2^32 is below 0.3");
    assert!(!ratio(0.05).samples(trace));
}

#[test]
fn the_high_half_of_the_trace_id_does_not_matter() {
    let other_high = TraceId::from_traceparent(
        "00-ffffffffffffffff0000000000000001-00f067aa0ba902b7-01",
    )
    .unwrap();
    let low_only = TraceId::from_traceparent(
        "00-00000000000000010000000000000001-00f067aa0ba902b7-01",
    )
    .unwrap();
    assert_eq!(ratio(0.5).samples(other_high), ratio(0.5).samples(low_only));
    assert!(ratio(0.5).samples(low_only));
}
