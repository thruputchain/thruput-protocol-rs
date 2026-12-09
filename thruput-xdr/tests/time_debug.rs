//! Timepoints print as UTC timestamps and spans as durations, alone or inside
//! derived types.

use core::time::Duration;

use thruput_xdr::types::{TimePoint, TimeSpan};

fn at(secs: u64, nanos: u32) -> TimePoint {
    TimePoint::UNIX_EPOCH
        + TimeSpan::from_duration(Duration::new(secs, nanos)).unwrap()
}

#[test]
fn a_timepoint_prints_as_a_utc_timestamp() {
    assert_eq!(
        format!("{:?}", TimePoint::UNIX_EPOCH),
        "TimePoint(1970-01-01T00:00:00Z)"
    );
    assert_eq!(
        format!("{:?}", at(1_700_000_000, 0)),
        "TimePoint(2023-11-14T22:13:20Z)"
    );
    // The last second of a leap day, and the days a century's leap rule
    // decides.
    assert_eq!(
        format!("{:?}", at(1_709_251_199, 0)),
        "TimePoint(2024-02-29T23:59:59Z)"
    );
    assert_eq!(
        format!("{:?}", at(951_782_400, 0)),
        "TimePoint(2000-02-29T00:00:00Z)"
    );
    assert_eq!(
        format!("{:?}", at(4_107_542_400, 0)),
        "TimePoint(2100-03-01T00:00:00Z)"
    );
}

#[test]
fn the_fraction_of_a_second_drops_trailing_zeros() {
    assert_eq!(
        format!("{:?}", at(1_700_000_000, 500_000_000)),
        "TimePoint(2023-11-14T22:13:20.5Z)"
    );
    assert_eq!(
        format!("{:?}", at(1_700_000_000, 120_000)),
        "TimePoint(2023-11-14T22:13:20.00012Z)"
    );
    assert_eq!(
        format!("{:?}", TimePoint::from_unix_nanos(1)),
        "TimePoint(1970-01-01T00:00:00.000000001Z)"
    );
}

#[test]
fn the_latest_timepoint_prints_in_full() {
    assert_eq!(
        format!("{:?}", TimePoint::from_unix_nanos(u64::MAX)),
        "TimePoint(2554-07-21T23:34:33.709551615Z)"
    );
}

#[test]
fn a_span_prints_as_a_duration() {
    assert_eq!(format!("{:?}", TimeSpan::ZERO), "TimeSpan(0ns)");
    assert_eq!(format!("{:?}", TimeSpan::from_nanos(1)), "TimeSpan(1ns)");
    assert_eq!(
        format!(
            "{:?}",
            TimeSpan::from_duration(Duration::from_millis(1_500)).unwrap()
        ),
        "TimeSpan(1.5s)"
    );
    assert_eq!(format!("{:?}", TimeSpan::from_days(7)), "TimeSpan(604800s)");
    assert_eq!(
        format!("{:.1?}", TimeSpan::from_nanos(1_234_567_890)),
        "TimeSpan(1.2s)"
    );
}

#[test]
fn wrappers_inherit_the_time_forms() {
    #[derive(Debug)]
    #[allow(dead_code)]
    struct Lease {
        start: TimePoint,
        term: TimeSpan,
    }

    let lease = Lease {
        start: at(1_700_000_000, 0),
        term: TimeSpan::from_hours(1),
    };
    assert_eq!(
        format!("{lease:?}"),
        "Lease { start: TimePoint(2023-11-14T22:13:20Z), term: \
         TimeSpan(3600s) }"
    );
    assert_eq!(
        format!("{lease:#?}"),
        "Lease {
    start: TimePoint(
        2023-11-14T22:13:20Z,
    ),
    term: TimeSpan(
        3600s,
    ),
}"
    );
}
