//! The parts the playback and microphone roles share.
use super::opens_subscription;
use crate::session_native::service_client::{StatusUpdate, tests::fixture_initial};

/// Both roles resend the current state on the first status of a subscription
/// and only then.
#[test]
fn only_the_first_status_of_a_subscription_opens_it() {
    let (_pipes, initial) = fixture_initial().unwrap();
    assert!(opens_subscription(&StatusUpdate::Opened(initial)));
    let observation = fixture_initial().unwrap().1.into_observation();
    assert!(!opens_subscription(&StatusUpdate::Event(observation)));
    assert!(!opens_subscription(&StatusUpdate::Reconnecting));
}
