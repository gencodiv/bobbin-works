//! Local wall-clock resolution against an IANA zone.
//!
//! A site stores an IANA zone name, never a fixed offset. A local wall-clock
//! time is resolved to a UTC instant through that zone. Spring-forward gaps are
//! nonexistent; fall-back overlaps are ambiguous and disambiguated with an
//! explicit fold.

use chrono::{DateTime, LocalResult, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;

use crate::error::{BobbinError, ErrorCode};

/// The result of resolving a local wall-clock time in a zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalResolution {
    /// Exactly one instant matches.
    Single(DateTime<Utc>),
    /// A fall-back overlap produced two instants, in chronological order.
    Ambiguous {
        first: DateTime<Utc>,
        second: DateTime<Utc>,
    },
    /// The local time fell inside a spring-forward gap and does not exist.
    Nonexistent,
}

/// Which occurrence to pick for an ambiguous (fall-back) local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    /// The first (earlier) occurrence.
    First,
    /// The second (later) occurrence.
    Second,
}

/// Resolve a local wall-clock time to all matching instants.
pub fn resolve_local(zone: &Tz, local: NaiveDateTime) -> LocalResolution {
    match zone.from_local_datetime(&local) {
        LocalResult::Single(dt) => LocalResolution::Single(dt.with_timezone(&Utc)),
        LocalResult::Ambiguous(a, b) => LocalResolution::Ambiguous {
            first: a.with_timezone(&Utc),
            second: b.with_timezone(&Utc),
        },
        LocalResult::None => LocalResolution::Nonexistent,
    }
}

/// Resolve a local wall-clock time to a single instant.
///
/// Nonexistent times (spring-forward gaps) are rejected rather than silently
/// normalized. Ambiguous times (fall-back overlaps) use the explicit fold.
pub fn resolve_required(
    zone: &Tz,
    local: NaiveDateTime,
    fold: Fold,
    zone_name: &str,
) -> Result<DateTime<Utc>, BobbinError> {
    match resolve_local(zone, local) {
        LocalResolution::Single(dt) => Ok(dt),
        LocalResolution::Ambiguous { first, second } => Ok(match fold {
            Fold::First => first,
            Fold::Second => second,
        }),
        LocalResolution::Nonexistent => Err(BobbinError::new(
            ErrorCode::NonexistentLocalTime,
            format!("local time {} does not exist in zone {}", local, zone_name),
        )
        .zone(zone_name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDateTime;

    fn zone() -> Tz {
        "Europe/Berlin".parse().unwrap()
    }

    #[test]
    fn spring_forward_gap_is_nonexistent() {
        // 2026-03-29 02:15 does not exist in Europe/Berlin (02:00 -> 03:00).
        let local =
            NaiveDateTime::parse_from_str("2026-03-29T02:15:00", "%Y-%m-%dT%H:%M:%S").unwrap();
        assert_eq!(resolve_local(&zone(), local), LocalResolution::Nonexistent);
    }

    #[test]
    fn nonexistent_time_is_rejected() {
        let local =
            NaiveDateTime::parse_from_str("2026-03-29T02:15:00", "%Y-%m-%dT%H:%M:%S").unwrap();
        let err = resolve_required(&zone(), local, Fold::First, "Europe/Berlin").unwrap_err();
        assert_eq!(err.code, ErrorCode::NonexistentLocalTime);
    }

    #[test]
    fn fall_back_is_ambiguous() {
        // 2026-10-25 02:30 occurs twice in Europe/Berlin (03:00 -> 02:00).
        let local =
            NaiveDateTime::parse_from_str("2026-10-25T02:30:00", "%Y-%m-%dT%H:%M:%S").unwrap();
        match resolve_local(&zone(), local) {
            LocalResolution::Ambiguous { first, second } => {
                assert!(second > first);
            }
            other => panic!("expected ambiguous, got {:?}", other),
        }
    }
}
