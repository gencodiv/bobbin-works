//! Shift patterns and their materialized instances.
//!
//! A shift pattern is a template (a name, a local start time, a local end time,
//! and the resources it covers). A shift instance is one materialized half-open
//! interval on the UTC timeline with a production date. Duration is always
//! derived from the two instants, never stored beside them.

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use chrono_tz::Tz;
use serde::Serialize;

use crate::error::{BobbinError, ErrorCode};
use crate::interval::Interval;
use crate::zone::{resolve_required, Fold};

/// A repeating shift template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShiftPattern {
    pub name: String,
    pub start: NaiveTime,
    pub end: NaiveTime,
    pub resources: Vec<String>,
}

/// One materialized shift instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShiftInstance {
    pub pattern: String,
    /// Local date of the shift start. A night shift belongs to its start date.
    pub production_date: NaiveDate,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// True when a daylight-saving transition changed the real duration.
    pub crosses_dst: bool,
    /// Nominal wall-clock duration in minutes.
    pub nominal_minutes: i64,
    /// Actual elapsed minutes on the UTC timeline.
    pub actual_minutes: i64,
    pub resources: Vec<String>,
}

impl ShiftInstance {
    pub fn interval(&self) -> Interval {
        Interval {
            start: self.start,
            end: self.end,
        }
    }
}

/// Materialize one shift instance for a pattern on a production date in a zone.
///
/// A night shift whose end time is not after its start time is assumed to end
/// on the following local day. The production date is the local date of the
/// start. A shift that crosses a daylight-saving transition carries the
/// `crosses_dst` flag and its actual minutes differ from the nominal minutes.
pub fn materialize(
    pattern: &ShiftPattern,
    production_date: NaiveDate,
    zone: &Tz,
    zone_name: &str,
    fold: Fold,
) -> Result<ShiftInstance, BobbinError> {
    let start_local = production_date.and_time(pattern.start);
    let end_date = if pattern.end <= pattern.start {
        production_date
            .succ_opt()
            .ok_or_else(|| BobbinError::new(ErrorCode::InvalidInput, "shift end date overflow"))?
    } else {
        production_date
    };
    let end_local = end_date.and_time(pattern.end);

    let nominal_minutes = (end_local - start_local).num_minutes();

    let start = resolve_required(zone, start_local, fold, zone_name)?;
    let end = resolve_required(zone, end_local, fold, zone_name)?;
    if end <= start {
        return Err(BobbinError::new(
            ErrorCode::NonPositiveDuration,
            format!(
                "materialized shift '{}' end is not after its start",
                pattern.name
            ),
        )
        .zone(zone_name));
    }
    let actual_minutes = (end - start).num_minutes();

    Ok(ShiftInstance {
        pattern: pattern.name.clone(),
        production_date,
        start,
        end,
        crosses_dst: actual_minutes != nominal_minutes,
        nominal_minutes,
        actual_minutes,
        resources: pattern.resources.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn berlin() -> Tz {
        "Europe/Berlin".parse().unwrap()
    }

    fn pattern() -> ShiftPattern {
        ShiftPattern {
            name: "DAY".into(),
            start: NaiveTime::from_hms_opt(8, 0, 0).unwrap(),
            end: NaiveTime::from_hms_opt(16, 0, 0).unwrap(),
            resources: vec!["Mill".into()],
        }
    }

    #[test]
    fn day_shift_is_480_minutes_in_january() {
        let date = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        let inst = materialize(&pattern(), date, &berlin(), "Europe/Berlin", Fold::First).unwrap();
        assert_eq!(inst.nominal_minutes, 480);
        assert_eq!(inst.actual_minutes, 480);
        assert!(!inst.crosses_dst);
        assert_eq!(inst.production_date, date);
    }

    #[test]
    fn night_shift_crossing_spring_forward_loses_an_hour() {
        let night = ShiftPattern {
            name: "NIGHT".into(),
            start: NaiveTime::from_hms_opt(22, 0, 0).unwrap(),
            end: NaiveTime::from_hms_opt(6, 0, 0).unwrap(),
            resources: vec!["Mill".into()],
        };
        let date = NaiveDate::from_ymd_opt(2026, 3, 28).unwrap();
        let inst = materialize(&night, date, &berlin(), "Europe/Berlin", Fold::First).unwrap();
        // Nominal wall clock: 22:00 -> 06:00 = 8 hours.
        assert_eq!(inst.nominal_minutes, 480);
        // Spring-forward skips 02:00 -> 03:00, so 7 real hours.
        assert_eq!(inst.actual_minutes, 420);
        assert!(inst.crosses_dst);
        assert_eq!(inst.production_date, date);
    }
}
