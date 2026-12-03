use super::*;

const SECOND: Duration = Duration::from_secs(1);

#[test]
fn new_keeps_the_limits() {
    let limits = CelLimits::new(4096, 1000, SECOND).unwrap();

    assert_eq!(limits.max_expression_length(), 4096);
    assert_eq!(limits.max_cost(), 1000);
    assert_eq!(limits.eval_timeout(), SECOND);
}

#[test]
fn new_accepts_the_smallest_limits() {
    let limits = CelLimits::new(1, 1, Duration::from_nanos(1)).unwrap();

    assert_eq!(limits.max_expression_length(), 1);
    assert_eq!(limits.max_cost(), 1);
    assert_eq!(limits.eval_timeout(), Duration::from_nanos(1));
}

#[test]
fn new_rejects_zero_max_expression_length() {
    assert_eq!(
        CelLimits::new(0, 1000, SECOND),
        Err(CelLimitsError::ZeroMaxExpressionLength)
    );
}

#[test]
fn new_rejects_zero_max_cost() {
    assert_eq!(
        CelLimits::new(4096, 0, SECOND),
        Err(CelLimitsError::ZeroMaxCost)
    );
}

#[test]
fn new_rejects_zero_eval_timeout() {
    assert_eq!(
        CelLimits::new(4096, 1000, Duration::ZERO),
        Err(CelLimitsError::ZeroEvalTimeout)
    );
}

#[test]
fn new_reports_the_first_zero_limit() {
    assert_eq!(
        CelLimits::new(0, 0, Duration::ZERO),
        Err(CelLimitsError::ZeroMaxExpressionLength)
    );
    assert_eq!(
        CelLimits::new(1, 0, Duration::ZERO),
        Err(CelLimitsError::ZeroMaxCost)
    );
}

#[test]
fn config_limits_convert() {
    let config = ostrel_config::CelLimitsConfig {
        max_expression_length: u32::MAX,
        max_cost: 7,
        eval_timeout: ostrel_config::ConfigDuration::from_secs(1),
    };

    let limits = CelLimits::try_from(&config).unwrap();

    assert_eq!(
        limits.max_expression_length(),
        usize::try_from(u32::MAX).unwrap()
    );
    assert_eq!(limits.max_cost(), 7);
    assert_eq!(limits.eval_timeout(), SECOND);
}

#[test]
fn config_limits_are_validated() {
    let config = ostrel_config::CelLimitsConfig {
        max_expression_length: 4096,
        max_cost: 1000,
        eval_timeout: ostrel_config::ConfigDuration::ZERO,
    };

    assert_eq!(
        CelLimits::try_from(&config),
        Err(CelLimitsError::ZeroEvalTimeout)
    );
}
