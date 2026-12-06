//! Half-open intervals on the continuous UTC timeline.
//!
//! `[start, end)` means the instant `end` belongs to the next interval, so
//! adjacent intervals neither overlap nor leave a zero-width gap. This is the
//! invariant that makes union, intersection, and difference over the calendar
//! exact.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{BobbinError, ErrorCode};

/// A half-open interval `[start, end)` on the UTC timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interval {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

impl Interval {
    /// Build an interval, rejecting a non-positive duration.
    pub fn new(start: DateTime<Utc>, end: DateTime<Utc>) -> Result<Self, BobbinError> {
        if end <= start {
            return Err(BobbinError::new(
                ErrorCode::NonPositiveDuration,
                "interval end must be strictly after its start",
            ));
        }
        Ok(Interval { start, end })
    }

    /// Duration in whole minutes.
    pub fn minutes(&self) -> i64 {
        (self.end - self.start).num_minutes()
    }

    /// Half-open overlap: intervals that only touch at `end == start` do not overlap.
    pub fn overlaps(&self, other: &Interval) -> bool {
        self.start < other.end && other.start < self.end
    }

    /// Whether the instant is inside `[start, end)`.
    pub fn contains(&self, t: DateTime<Utc>) -> bool {
        self.start <= t && t < self.end
    }
}

/// Merge an arbitrary collection of intervals into a disjoint, sorted union.
/// Adjacent intervals (`a.end == b.start`) are merged.
pub fn union(intervals: impl IntoIterator<Item = Interval>) -> Vec<Interval> {
    let mut v: Vec<Interval> = intervals.into_iter().collect();
    v.sort_by_key(|i| i.start);
    let mut out: Vec<Interval> = Vec::new();
    for i in v {
        match out.last_mut() {
            Some(last) if i.start <= last.end => {
                if i.end > last.end {
                    last.end = i.end;
                }
            }
            _ => out.push(i),
        }
    }
    out
}

/// Subtract a set of intervals from a base set, returning the remainder.
/// `base` must be disjoint and sorted. `subtract` is sorted internally and
/// must be disjoint; the result is disjoint and sorted.
pub fn difference(base: &[Interval], subtract: &[Interval]) -> Vec<Interval> {
    let mut subtract: Vec<Interval> = subtract.to_vec();
    subtract.sort_by_key(|i| i.start);
    let mut out = Vec::new();
    for b in base {
        let mut cur = b.start;
        for s in &subtract {
            if s.end <= b.start || s.start >= b.end {
                continue;
            }
            if s.start > cur {
                out.push(Interval {
                    start: cur,
                    end: s.start,
                });
            }
            if s.end > cur {
                cur = s.end;
            }
            if cur >= b.end {
                break;
            }
        }
        if cur < b.end {
            out.push(Interval {
                start: cur,
                end: b.end,
            });
        }
    }
    out
}

/// Total seconds covered by a disjoint set of intervals, exact to the second.
///
/// This is the accounting unit for capacity, bottleneck selection, and
/// utilization; minute counters are derived from it by truncating once at the
/// aggregate, never per interval.
pub fn total_seconds(intervals: &[Interval]) -> i64 {
    intervals
        .iter()
        .map(|i| (i.end - i.start).num_seconds())
        .sum()
}

/// Total minutes covered by a disjoint set of intervals.
///
/// Durations derive from the exact instants. The aggregate truncates to whole
/// minutes, so second-level offsets in the input cancel out across interval
/// boundaries instead of each interval truncating independently (a 30-minute
/// downtime offset by 30 seconds then removes exactly 30 minutes, not 29).
pub fn total_minutes(intervals: &[Interval]) -> i64 {
    total_seconds(intervals) / 60
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    fn iv(start_min: i64, end_min: i64) -> Interval {
        let base = Utc.with_ymd_and_hms(2026, 1, 5, 0, 0, 0).unwrap();
        Interval {
            start: base + Duration::minutes(start_min),
            end: base + Duration::minutes(end_min),
        }
    }

    #[test]
    fn half_open_adjacency_does_not_overlap() {
        let a = iv(0, 60);
        let b = iv(60, 120);
        assert!(!a.overlaps(&b));
    }

    #[test]
    fn union_merges_adjacent() {
        let out = union(vec![iv(0, 60), iv(60, 120), iv(200, 300)]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].minutes(), 120);
        assert_eq!(out[1].minutes(), 100);
    }

    #[test]
    fn difference_splits_across_a_subtracted_middle() {
        let base = [iv(0, 480)];
        let sub = [iv(60, 90)];
        let out = difference(&base, &sub);
        assert_eq!(out.len(), 2);
        assert_eq!(total_minutes(&out), 450);
    }

    #[test]
    fn non_positive_duration_rejected() {
        let t = Utc.with_ymd_and_hms(2026, 1, 5, 8, 0, 0).unwrap();
        assert!(Interval::new(t, t).is_err());
        assert!(Interval::new(t, t - Duration::minutes(1)).is_err());
    }
}
