use ostrel_bench::postgres_reading::Reading;

use super::readings_told;

const BEFORE: &str = "100|2|30|40|5|600|7000|80|9000\n";
const AFTER: &str = "110|3|33|44|6|650|7900|95|9600\n";

#[test]
fn a_postgres_window_is_told_beside_its_row() {
    let before = Reading::parse(BEFORE, 12_000).unwrap();
    let after = Reading::parse(AFTER, 17_000).unwrap();

    let told = readings_told("unary call, 1 in flight", None, Some((before, after))).unwrap();

    assert_eq!(
        told,
        [
            "postgres over unary call, 1 in flight: CPU 5 ms; 10 commits, 1 rollbacks; rows 3 inserted, 4 updated, 1 deleted; blocks 900 hit, 50 read (pg_stat_database); 15 statements in 0 ms (pg_stat_statements)"
        ]
    );
}

#[test]
fn a_rig_that_read_no_backend_tells_nothing() {
    assert_eq!(
        readings_told("unary call, 1 in flight", None, None).unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn a_postgres_reading_that_went_back_fails_the_row() {
    let later = Reading::parse(AFTER, 17_000).unwrap();
    let earlier = Reading::parse(BEFORE, 12_000).unwrap();

    assert!(readings_told("row", None, Some((later, earlier))).is_err());
}
