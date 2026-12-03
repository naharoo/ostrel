use super::*;
use crate::admin_api::test_support::CapturedLog;

fn actor() -> Actor {
    Actor {
        subject: "ann".to_owned(),
        ip: Some("10.0.0.1".to_owned()),
    }
}

#[test]
fn a_push_is_audited_with_its_actor_its_target_and_its_outcome() {
    let log = CapturedLog::default();
    let actor = actor();

    {
        let _guard = log.guard();
        record_push(&actor, "acme.orders.v1", "compatible with revision 2");
    }

    assert_eq!(
        log.text(),
        " INFO ostrel::audit: action=\"contract.pushed\" surface=\"admin_api\" \
         subject=\"ann\" ip=Some(\"10.0.0.1\") target=\"acme.orders.v1\" outcome=\"accepted\" \
         details=\"compatible with revision 2\"\n"
    );
}

#[test]
fn a_forced_push_is_audited_as_forced() {
    let log = CapturedLog::default();
    let actor = actor();

    {
        let _guard = log.guard();
        record_forced_push(
            &actor,
            "acme.orders.v1",
            "forced over 1 breaking change from revision 2",
        );
    }

    assert_eq!(
        log.text(),
        " INFO ostrel::audit: action=\"contract.pushed_forced\" surface=\"admin_api\" \
         subject=\"ann\" ip=Some(\"10.0.0.1\") target=\"acme.orders.v1\" outcome=\"accepted\" \
         details=\"forced over 1 breaking change from revision 2\"\n"
    );
}

#[test]
fn an_ownership_denial_is_audited_as_denied() {
    let log = CapturedLog::default();
    let actor = actor();

    {
        let _guard = log.guard();
        record_ownership_denied(
            &actor,
            "acme.orders.v1",
            "the registry.ownership rule of prefix `acme.` does not allow pushing acme.orders.v1",
        );
    }

    assert_eq!(
        log.text(),
        " INFO ostrel::audit: action=\"contract.ownership_denied\" surface=\"admin_api\" \
         subject=\"ann\" ip=Some(\"10.0.0.1\") target=\"acme.orders.v1\" outcome=\"denied\" \
         details=\"the registry.ownership rule of prefix `acme.` does not allow pushing acme.orders.v1\"\n"
    );
}

#[test]
fn a_refused_role_is_audited_as_a_control_denial() {
    let log = CapturedLog::default();
    let actor = actor();

    {
        let _guard = log.guard();
        record_control_denied(&actor, "the bearer token grants no control role");
    }

    assert_eq!(
        log.text(),
        " INFO ostrel::audit: action=\"control.denied\" surface=\"admin_api\" \
         subject=\"ann\" ip=Some(\"10.0.0.1\") target=\"\" outcome=\"denied\" \
         details=\"the bearer token grants no control role\"\n"
    );
}
