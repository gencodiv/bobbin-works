//! Daylight-saving elapsed times.

use bobbin_works::calendar::{materialize, ShiftPattern};
use bobbin_works::zone::Fold;
use chrono::{NaiveDate, NaiveTime};
use chrono_tz::Tz;

fn berlin() -> Tz {
    "Europe/Berlin".parse().unwrap()
}

fn night() -> ShiftPattern {
    ShiftPattern {
        name: "NIGHT".into(),
        start: NaiveTime::from_hms_opt(22, 0, 0).unwrap(),
        end: NaiveTime::from_hms_opt(6, 0, 0).unwrap(),
        resources: vec!["Mill".into()],
    }
}

#[test]
fn night_shift_crossing_spring_forward_is_420_minutes() {
    // Saturday 2026-03-28 22:00 -> Sunday 06:00. Europe/Berlin springs forward
    // on Sunday 2026-03-29 (02:00 -> 03:00), so 8 nominal hours become 7 real.
    let date = NaiveDate::from_ymd_opt(2026, 3, 28).unwrap();
    let inst = materialize(&night(), date, &berlin(), "Europe/Berlin", Fold::First).unwrap();
    assert_eq!(inst.nominal_minutes, 480);
    assert_eq!(inst.actual_minutes, 420);
    assert!(inst.crosses_dst);
    assert_eq!(inst.production_date, date);
}

#[test]
fn night_shift_crossing_fall_back_is_540_minutes() {
    // Saturday 2026-10-24 22:00 -> Sunday 06:00. Europe/Berlin falls back on
    // Sunday 2026-10-25 (03:00 -> 02:00), so 8 nominal hours become 9 real.
    let date = NaiveDate::from_ymd_opt(2026, 10, 24).unwrap();
    let inst = materialize(&night(), date, &berlin(), "Europe/Berlin", Fold::First).unwrap();
    assert_eq!(inst.nominal_minutes, 480);
    assert_eq!(inst.actual_minutes, 540);
    assert!(inst.crosses_dst);
}
