use super::*;

const TEXT: &str = r#"# HELP ostrel_calls_total Calls ended.
# TYPE ostrel_calls_total counter
ostrel_calls_total{op="acme.orders.v1.Orders/Create",outcome="OK",node="n_1"} 3
ostrel_calls_total{op="acme.orders.v1.Orders/Create",outcome="OK",node="n_2"} 2
ostrel_calls_total{op="acme.orders.v1.Orders/Move",outcome="NO_RESPONDERS",node="n_1"} 1
ostrel_up 1
# EOF
"#;

#[test]
fn comments_and_blank_lines_are_not_samples() {
    let samples = parse(TEXT);

    assert_eq!(samples.len(), 4);
}

#[test]
fn a_sample_has_its_name_its_labels_and_its_value() {
    let samples = parse(TEXT);

    assert_eq!(samples[0].name, "ostrel_calls_total");
    assert_eq!(samples[0].label("outcome"), Some("OK"));
    assert_eq!(samples[0].label("node"), Some("n_1"));
    assert!((samples[0].value - 3.0).abs() < f64::EPSILON);
}

#[test]
fn a_series_with_no_labels_is_a_sample_with_none() {
    let samples = parse(TEXT);

    assert_eq!(samples[3].name, "ostrel_up");
    assert!(samples[3].labels.is_empty());
}

#[test]
fn the_sum_adds_the_samples_that_match_every_label_asked() {
    let samples = parse(TEXT);

    assert!((sum(&samples, "ostrel_calls_total", &[("outcome", "OK")]) - 5.0).abs() < f64::EPSILON);
    assert!(
        (sum(
            &samples,
            "ostrel_calls_total",
            &[("outcome", "OK"), ("node", "n_2")]
        ) - 2.0)
            .abs()
            < f64::EPSILON
    );
}

#[test]
fn the_sum_of_a_series_that_does_not_exist_is_zero() {
    assert!(sum(&parse(TEXT), "ostrel_nothing_total", &[]).abs() < f64::EPSILON);
}

#[test]
fn an_escaped_quote_in_a_label_value_is_part_of_the_value() {
    let samples = parse(r#"series{note="say \"hi\"",kind="x"} 1"#);

    assert_eq!(samples[0].label("note"), Some(r#"say "hi""#));
    assert_eq!(samples[0].label("kind"), Some("x"));
}

#[test]
fn a_line_that_is_not_a_sample_is_left_out() {
    assert_eq!(parse("not a sample"), Vec::<Sample>::new());
    assert_eq!(parse("series{unterminated=\"x} 1"), Vec::<Sample>::new());
}

#[test]
fn a_type_line_declares_the_type_of_its_metric_and_a_sample_line_declares_none() {
    let declared = types(TEXT);

    assert_eq!(
        declared,
        BTreeMap::from([("ostrel_calls_total".to_owned(), "counter".to_owned())])
    );
}
