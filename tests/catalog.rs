//! The pinned catalog, including the measurements nothing prints yet.

#[test]
fn carries_error_and_speed_measurements_for_the_intended_engine() {
    let catalog = nocap::models::catalog().unwrap();
    assert_eq!(catalog.transcribe_cpp, "0.6.0");

    let nano = catalog
        .models
        .iter()
        .find(|m| m.id == "cohere-transcribe-2.0-nano")
        .unwrap();
    assert_eq!(nano.error_percent["en"], 4.05);
    assert_eq!(nano.error_percent["fr"], 4.86);
    assert_eq!(nano.speed.accelerated, Some(31.34));
    assert_eq!(nano.speed.cpu, Some(18.925));
}
