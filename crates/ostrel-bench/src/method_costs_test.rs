use crate::method_costs::{MethodCost, method_costs, method_lines};

fn report(admit: (f64, f64), claim: (f64, f64)) -> String {
    format!(
        "# TYPE ostrel_backend_requests_seconds histogram\n\
ostrel_backend_requests_seconds_sum{{method=\"admit\"}} {}\n\
ostrel_backend_requests_seconds_count{{method=\"admit\"}} {}\n\
ostrel_backend_requests_seconds_bucket{{method=\"admit\",le=\"0.1\"}} 9\n\
ostrel_backend_requests_seconds_sum{{method=\"claim_invocations\"}} {}\n\
ostrel_backend_requests_seconds_count{{method=\"claim_invocations\"}} {}\n\
ostrel_other_seconds_count{{method=\"admit\"}} 99\n",
        admit.0, admit.1, claim.0, claim.1
    )
}

#[test]
fn a_method_costs_what_its_series_grew_by_between_two_readings() {
    let before = report((1.0, 10.0), (2.0, 20.0));
    let after = report((1.5, 14.0), (5.0, 50.0));

    let costs = method_costs(&before, &after);

    assert_eq!(
        costs,
        vec![
            MethodCost {
                method: "claim_invocations".to_owned(),
                calls: 30.0,
                seconds: 3.0
            },
            MethodCost {
                method: "admit".to_owned(),
                calls: 4.0,
                seconds: 0.5
            },
        ]
    );
}

#[test]
fn a_method_called_in_neither_reading_is_not_listed() {
    let same = report((1.0, 10.0), (2.0, 20.0));

    assert_eq!(method_costs(&same, &same), Vec::new());
}

#[test]
fn a_method_first_called_after_the_first_reading_costs_all_it_has() {
    let costs = method_costs("", &report((0.5, 4.0), (0.0, 0.0)));

    assert_eq!(
        costs,
        vec![MethodCost {
            method: "admit".to_owned(),
            calls: 4.0,
            seconds: 0.5
        }]
    );
}

#[test]
fn a_line_tells_the_calls_and_the_milliseconds_per_call_of_the_window_and_per_call_of_the_method() {
    let costs = vec![MethodCost {
        method: "claim_invocations".to_owned(),
        calls: 30.0,
        seconds: 3.0,
    }];

    assert_eq!(
        method_lines(&costs, 10),
        vec![
            "backend method claim_invocations: 3.00 calls and 300.000 ms per call of the window, 100.000 ms per call of the method"
                .to_owned()
        ]
    );
}

#[test]
fn no_line_is_told_for_a_window_of_no_calls() {
    let costs = vec![MethodCost {
        method: "admit".to_owned(),
        calls: 1.0,
        seconds: 1.0,
    }];

    assert_eq!(method_lines(&costs, 0), Vec::<String>::new());
}
