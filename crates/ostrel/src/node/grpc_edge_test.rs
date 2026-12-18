use super::*;

#[test]
fn a_grpc_listener_lets_a_user_hold_sixty_four_long_streams() {
    assert_eq!(user_streams().cap(), 64);
}

#[test]
fn every_listener_has_streams_of_its_own() {
    let streams = (user_streams(), user_streams());

    assert!(!streams.0.shares_places_with(&streams.1));
}
