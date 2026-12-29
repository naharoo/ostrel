use std::time::Duration;

use crate::command_stats::CommandStats;

use super::command_lines;

fn window() -> CommandStats {
    CommandStats::parse(
        "cmdstat_evalsha:calls=500,usec=250000,usec_per_call=500.00,rejected_calls=0,failed_calls=0\r\n\
         cmdstat_publish:calls=20,usec=400,usec_per_call=20.00,rejected_calls=0,failed_calls=0\r\n",
    )
    .expect("readable")
}

#[test]
fn each_line_names_the_calls_in_flight_of_its_window() {
    for in_flight in [1_usize, 64, 256] {
        let lines = command_lines(in_flight, &window(), Duration::from_secs(2));
        assert_eq!(
            lines,
            vec![
                format!(
                    "redis during {in_flight} in flight: evalsha 500 calls, 250/s, 250000 us in all (12.5% of the run)"
                ),
                format!(
                    "redis during {in_flight} in flight: eval 0 calls, 0/s, 0 us in all (0.0% of the run)"
                ),
                format!(
                    "redis during {in_flight} in flight: publish 20 calls, 10/s, 400 us in all (0.0% of the run)"
                ),
            ]
        );
    }
}
