//! Error handling and the "no future capacity" case.

use bobbin_works::{resolve, schedule, ErrorCode, ScheduleInput};

fn resolve_json(json: &str) -> Result<bobbin_works::model::Resolved, bobbin_works::BobbinError> {
    let input: ScheduleInput = serde_json::from_str(json).unwrap();
    resolve(&input)
}

#[test]
fn overlapping_downtime_rejected() {
    let json = r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "reason_codes": [ { "code": "PM-01", "category": "planned" } ],
      "downtime": [
        { "resource": "Mill", "start": "2026-01-05T09:00:00", "end": "2026-01-05T09:30:00", "reason": "PM-01", "category": "planned" },
        { "resource": "Mill", "start": "2026-01-05T09:15:00", "end": "2026-01-05T09:45:00", "reason": "PM-01", "category": "planned" }
      ],
      "products": [ { "name": "A", "route": [ { "resource": "Mill", "minutes": 5 } ] } ],
      "orders": [ { "product": "A", "quantity": 1 } ]
    }"#;
    let err = resolve_json(json).unwrap_err();
    assert_eq!(err.code, ErrorCode::OverlappingDowntime);
}

#[test]
fn unattributed_downtime_rejected() {
    let json = r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "reason_codes": [ { "code": "PM-01", "category": "planned" } ],
      "downtime": [
        { "resource": "Mill", "start": "2026-01-05T20:00:00", "end": "2026-01-05T20:30:00", "reason": "PM-01", "category": "planned" }
      ],
      "products": [ { "name": "A", "route": [ { "resource": "Mill", "minutes": 5 } ] } ],
      "orders": [ { "product": "A", "quantity": 1 } ]
    }"#;
    let err = resolve_json(json).unwrap_err();
    assert_eq!(err.code, ErrorCode::UnattributedEvent);
}

#[test]
fn nonexistent_local_time_rejected() {
    // 2026-03-29 02:15 is inside the Europe/Berlin spring-forward gap.
    let json = r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-03-29"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "reason_codes": [ { "code": "PM-01", "category": "planned" } ],
      "downtime": [
        { "resource": "Mill", "start": "2026-03-29T02:15:00", "end": "2026-03-29T02:45:00", "reason": "PM-01", "category": "planned" }
      ],
      "products": [ { "name": "A", "route": [ { "resource": "Mill", "minutes": 5 } ] } ],
      "orders": [ { "product": "A", "quantity": 1 } ]
    }"#;
    let err = resolve_json(json).unwrap_err();
    assert_eq!(err.code, ErrorCode::NonexistentLocalTime);
}

#[test]
fn invalid_zone_rejected() {
    let json = r#"{
      "site": { "name": "X", "zone": "Not/AZone" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "products": [ { "name": "A", "route": [ { "resource": "Mill", "minutes": 5 } ] } ],
      "orders": [ { "product": "A", "quantity": 1 } ]
    }"#;
    let err = resolve_json(json).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidZone);
}

#[test]
fn unknown_reason_code_rejected() {
    let json = r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "reason_codes": [ { "code": "PM-01", "category": "planned" } ],
      "downtime": [
        { "resource": "Mill", "start": "2026-01-05T09:00:00", "end": "2026-01-05T09:30:00", "reason": "XX-99", "category": "planned" }
      ],
      "products": [ { "name": "A", "route": [ { "resource": "Mill", "minutes": 5 } ] } ],
      "orders": [ { "product": "A", "quantity": 1 } ]
    }"#;
    let err = resolve_json(json).unwrap_err();
    assert_eq!(err.code, ErrorCode::UnknownReasonCode);
}

#[test]
fn no_future_capacity_reports_no_eligible_shift() {
    // Berlin-like fixture with recurring=false: deferred work has no next shift.
    let json = r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "recurring": false,
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill", "Drill", "Assemble"] } ],
      "resources": ["Mill", "Drill", "Assemble"],
      "reason_codes": [ { "code": "PM-01", "category": "planned" } ],
      "downtime": [
        { "resource": "Mill", "start": "2026-01-05T09:00:00", "end": "2026-01-05T09:30:00", "reason": "PM-01", "category": "planned" }
      ],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 5 }, { "resource": "Drill", "minutes": 2 }, { "resource": "Assemble", "minutes": 1 } ] },
        { "name": "B", "route": [ { "resource": "Mill", "minutes": 8 }, { "resource": "Drill", "minutes": 3 }, { "resource": "Assemble", "minutes": 1 } ] },
        { "name": "C", "route": [ { "resource": "Mill", "minutes": 10 }, { "resource": "Drill", "minutes": 4 }, { "resource": "Assemble", "minutes": 2 } ] }
      ],
      "orders": [
        { "product": "A", "quantity": 40 },
        { "product": "B", "quantity": 25 },
        { "product": "C", "quantity": 10 }
      ],
      "sequence": ["A", "B", "C"]
    }"#;
    let input: ScheduleInput = serde_json::from_str(json).unwrap();
    let resolved = resolve(&input).unwrap();
    let out = schedule(&resolved).unwrap();
    assert_eq!(out.deferred.len(), 1);
    assert_eq!(out.deferred[0].product, "C");
    assert_eq!(out.deferred[0].quantity, 5);
    assert_eq!(out.deferred[0].next_production_date, None);
}
