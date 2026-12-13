use chrono::{Duration, Utc};

use super::relative_age;

#[test]
fn relative_age_uses_the_largest_whole_unit() {
    let now = Utc::now();
    assert_eq!(relative_age(now - Duration::seconds(5), now), "now");
    assert_eq!(relative_age(now - Duration::minutes(6), now), "6m");
    assert_eq!(relative_age(now - Duration::hours(3), now), "3h");
    assert_eq!(relative_age(now - Duration::days(1), now), "1d");
}

#[test]
fn relative_age_clamps_future_timestamps() {
    let now = Utc::now();
    assert_eq!(relative_age(now + Duration::minutes(5), now), "now");
}
