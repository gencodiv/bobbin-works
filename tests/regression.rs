//! Regression cases for the Bobbin Works CLI blockers found in review.
//!
//! Each test is a minimized synthetic reproduction of one reported defect,
//! exercised through the public `resolve` / `capacity` / `schedule` surface so
//! the assertion is what a user observes, not how the code is arranged.

use bobbin_works::{buffer_color, resolve, schedule, BufferColor, ErrorCode, ScheduleInput};

fn resolve_json(json: &str) -> Result<bobbin_works::model::Resolved, bobbin_works::BobbinError> {
    let input: ScheduleInput = serde_json::from_str(json).unwrap();
    resolve(&input)
}

/// The Berlin base fixture: one DAY shift on Mill/Drill/Assemble, Mill downtime
/// 09:00-09:30, products A/B/C.
fn berlin_json() -> String {
    r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00",
                    "resources": ["Mill", "Drill", "Assemble"] } ],
      "resources": ["Mill", "Drill", "Assemble"],
      "reason_codes": [ { "code": "PM-01", "category": "planned" } ],
      "downtime": [
        { "resource": "Mill", "start": "2026-01-05T09:00:00",
          "end": "2026-01-05T09:30:00", "reason": "PM-01", "category": "planned" }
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
    }"#
    .to_string()
}

#[test]
fn unsorted_downtime_does_not_change_capacity() {
    // The same two Mill downtimes listed out of chronological order must give
    // the same available time as the sorted listing (480 - 30 - 60 = 390).
    let mut sorted_val: serde_json::Value = serde_json::from_str(&berlin_json()).unwrap();
    sorted_val["downtime"] = serde_json::json!([
        { "resource": "Mill", "start": "2026-01-05T09:00:00", "end": "2026-01-05T09:30:00", "reason": "PM-01", "category": "planned" },
        { "resource": "Mill", "start": "2026-01-05T10:00:00", "end": "2026-01-05T11:00:00", "reason": "PM-01", "category": "planned" }
    ]);
    let mut unsorted_val: serde_json::Value = serde_json::from_str(&berlin_json()).unwrap();
    unsorted_val["downtime"] = serde_json::json!([
        { "resource": "Mill", "start": "2026-01-05T10:00:00", "end": "2026-01-05T11:00:00", "reason": "PM-01", "category": "planned" },
        { "resource": "Mill", "start": "2026-01-05T09:00:00", "end": "2026-01-05T09:30:00", "reason": "PM-01", "category": "planned" }
    ]);

    let sorted_resolved =
        resolve(&serde_json::from_value::<ScheduleInput>(sorted_val).unwrap()).unwrap();
    let unsorted_resolved =
        resolve(&serde_json::from_value::<ScheduleInput>(unsorted_val).unwrap()).unwrap();
    let s_rows = bobbin_works::capacity::capacity(&sorted_resolved).unwrap();
    let u_rows = bobbin_works::capacity::capacity(&unsorted_resolved).unwrap();
    for (a, b) in s_rows.iter().zip(u_rows.iter()) {
        assert_eq!(a.resource, b.resource);
        assert_eq!(a.available_minutes, b.available_minutes);
    }
    assert_eq!(s_rows[0].available_minutes, 390);
}

#[test]
fn reentrant_route_is_rejected() {
    let json = r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill", "Drill"] } ],
      "resources": ["Mill", "Drill"],
      "products": [ { "name": "A", "route": [
        { "resource": "Mill", "minutes": 5 },
        { "resource": "Drill", "minutes": 2 },
        { "resource": "Mill", "minutes": 3 } ] } ],
      "orders": [ { "product": "A", "quantity": 2 } ]
    }"#;
    let err = resolve_json(json).unwrap_err();
    assert_eq!(err.code, ErrorCode::UnsupportedRoute);
}

#[test]
fn partial_sequence_is_rejected() {
    let json = berlin_json().replace(
        "\"sequence\": [\"A\", \"B\", \"C\"]",
        "\"sequence\": [\"A\"]",
    );
    let err = resolve_json(&json).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(err.message.contains("omits product"), "{}", err.message);
}

#[test]
fn duplicate_sequence_is_rejected() {
    let json = berlin_json().replace(
        "\"sequence\": [\"A\", \"B\", \"C\"]",
        "\"sequence\": [\"A\", \"A\"]",
    );
    let err = resolve_json(&json).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(err.message.contains("more than once"), "{}", err.message);
}

#[test]
fn zero_capacity_with_positive_demand_is_bottleneck() {
    // Drill and Assemble carry demand but no shift covers them.
    let json = r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill", "Drill", "Assemble"],
      "reason_codes": [ { "code": "PM-01", "category": "planned" } ],
      "downtime": [
        { "resource": "Mill", "start": "2026-01-05T09:00:00", "end": "2026-01-05T09:30:00", "reason": "PM-01", "category": "planned" }
      ],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 5 }, { "resource": "Drill", "minutes": 2 }, { "resource": "Assemble", "minutes": 1 } ] }
      ],
      "orders": [ { "product": "A", "quantity": 100 } ]
    }"#;
    let resolved = resolve_json(json).unwrap();
    let rows = bobbin_works::capacity::capacity(&resolved).unwrap();
    let drill = rows.iter().find(|r| r.resource == "Drill").unwrap();
    assert!(drill.is_bottleneck, "Drill must be the bottleneck");
    assert_eq!(drill.available_minutes, 0);
    assert_eq!(drill.demand_minutes, 200);
    assert_eq!(drill.demand_utilization, None);
    assert_eq!(drill.demand_minutes - drill.available_minutes, 200);
}

#[test]
fn demand_overflow_is_rejected() {
    // 10^18 units x 20 minutes exceeds i64::MAX and must error, not wrap.
    let json = r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "products": [ { "name": "A", "route": [ { "resource": "Mill", "minutes": 20 } ] } ],
      "orders": [ { "product": "A", "quantity": 1000000000000000000 } ]
    }"#;
    let resolved = resolve_json(json).unwrap();
    let err = bobbin_works::capacity::capacity(&resolved).unwrap_err();
    assert_eq!(err.code, ErrorCode::ArithmeticOverflow);
}

#[test]
fn unknown_field_is_rejected() {
    // A misspelled top-level key must not silently drop its content.
    let json = berlin_json().replace("\"downtime\"", "\"downtimes\"");
    let parsed: Result<ScheduleInput, _> = serde_json::from_str(&json);
    assert!(parsed.is_err(), "typo key must fail deserialization");
}

#[test]
fn negative_buffer_is_rejected() {
    let json = r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "time_buffer_minutes": -5,
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "products": [ { "name": "A", "route": [ { "resource": "Mill", "minutes": 5 } ] } ],
      "orders": [ { "product": "A", "quantity": 1 } ]
    }"#;
    let err = resolve_json(json).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(err.message.contains("non-negative"), "{}", err.message);
}

#[test]
fn duplicate_resource_is_rejected() {
    let json = berlin_json().replace(
        "\"resources\": [\"Mill\", \"Drill\", \"Assemble\"]",
        "\"resources\": [\"Mill\", \"Drill\", \"Assemble\", \"Mill\"]",
    );
    let err = resolve_json(&json).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(
        err.message.contains("duplicate resource"),
        "{}",
        err.message
    );
}

#[test]
fn duplicate_production_date_is_rejected() {
    let json = berlin_json().replace(
        "\"production_dates\": [\"2026-01-05\"]",
        "\"production_dates\": [\"2026-01-05\", \"2026-01-05\"]",
    );
    let err = resolve_json(&json).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(
        err.message.contains("duplicate production date"),
        "{}",
        err.message
    );
}

#[test]
fn duplicate_reason_code_is_rejected() {
    let json = berlin_json().replace(
        "\"reason_codes\": [ { \"code\": \"PM-01\", \"category\": \"planned\" } ]",
        "\"reason_codes\": [ { \"code\": \"PM-01\", \"category\": \"planned\" }, { \"code\": \"PM-01\", \"category\": \"unplanned\" } ]",
    );
    let err = resolve_json(&json).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(
        err.message.contains("duplicate reason code"),
        "{}",
        err.message
    );
}

#[test]
fn exact_ratio_tie_breaks_on_larger_excess() {
    // Mill 500/450 and Drill 1000/900 are the same ratio (10/9); the larger
    // excess (100 vs 50) must win, with integer arithmetic not float rounding.
    let json = r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "shifts": [
        { "name": "MILL", "start": "08:00", "end": "15:30", "resources": ["Mill"] },
        { "name": "DRILL", "start": "08:00", "end": "23:00", "resources": ["Drill"] }
      ],
      "resources": ["Mill", "Drill"],
      "products": [ { "name": "A", "route": [ { "resource": "Mill", "minutes": 5 }, { "resource": "Drill", "minutes": 10 } ] } ],
      "orders": [ { "product": "A", "quantity": 100 } ]
    }"#;
    let resolved = resolve_json(json).unwrap();
    let rows = bobbin_works::capacity::capacity(&resolved).unwrap();
    let bn = rows.iter().find(|r| r.is_bottleneck).unwrap();
    assert_eq!(bn.resource, "Drill");
    assert_eq!(bn.demand_minutes - bn.available_minutes, 100);
}

#[test]
fn downstream_respects_own_downtime() {
    // Drill has its own downtime 09:30-11:00; no Drill operation may run inside it.
    let mut v: serde_json::Value = serde_json::from_str(&berlin_json()).unwrap();
    let mut dt = v["downtime"].as_array().unwrap().clone();
    dt.push(serde_json::json!({ "resource": "Drill", "start": "2026-01-05T09:30:00", "end": "2026-01-05T11:00:00", "reason": "PM-01", "category": "planned" }));
    v["downtime"] = serde_json::Value::Array(dt);
    let resolved = resolve(&serde_json::from_value::<ScheduleInput>(v).unwrap()).unwrap();
    let out = schedule(&resolved).unwrap();
    let drill = out
        .downstream
        .iter()
        .find(|t| t.resource == "Drill")
        .unwrap();
    let downtime_start = chrono::DateTime::parse_from_rfc3339("2026-01-05T08:30:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc); // 09:30 local (UTC+1)
    let downtime_end = chrono::DateTime::parse_from_rfc3339("2026-01-05T10:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc); // 11:00 local
    for op in &drill.operations {
        for seg in &op.segments {
            assert!(
                seg.end <= downtime_start || seg.start >= downtime_end,
                "Drill operation runs inside its downtime: {:?}",
                seg
            );
        }
    }
}

#[test]
fn downstream_pauses_overnight_across_days() {
    // A two-day horizon: Drill must not run between day-1 close and day-2 open.
    let mut v: serde_json::Value = serde_json::from_str(&berlin_json()).unwrap();
    v["production_dates"] = serde_json::json!(["2026-01-05", "2026-01-06"]);
    v["downtime"] = serde_json::json!([]);
    v["reason_codes"] = serde_json::json!([]);
    v["products"] = serde_json::json!([
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 5 }, { "resource": "Drill", "minutes": 6 }, { "resource": "Assemble", "minutes": 1 } ] }
    ]);
    v["orders"] = serde_json::json!([ { "product": "A", "quantity": 96 } ]);
    v["sequence"] = serde_json::json!(["A"]);
    let resolved = resolve(&serde_json::from_value::<ScheduleInput>(v).unwrap()).unwrap();
    let out = schedule(&resolved).unwrap();
    let drill = out
        .downstream
        .iter()
        .find(|t| t.resource == "Drill")
        .unwrap();
    // Day 1 close 16:00 local = 15:00Z; day 2 open 08:00 local = 07:00Z.
    let day1_close = chrono::DateTime::parse_from_rfc3339("2026-01-05T15:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let day2_open = chrono::DateTime::parse_from_rfc3339("2026-01-06T07:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    for op in &drill.operations {
        for seg in &op.segments {
            assert!(
                seg.end <= day1_close || seg.start >= day2_open,
                "Drill operation occupies the overnight gap: {:?}",
                seg
            );
        }
    }
}

#[test]
fn downstream_tail_is_labeled_at_horizon_end() {
    // The last Drill operation of the Berlin fixture starts at the 16:00 shift
    // end and spills 4 minutes, labeled as a tail.
    let resolved =
        resolve(&serde_json::from_str::<ScheduleInput>(&berlin_json()).unwrap()).unwrap();
    let out = schedule(&resolved).unwrap();
    let drill = out
        .downstream
        .iter()
        .find(|t| t.resource == "Drill")
        .unwrap();
    let tails: Vec<_> = drill.operations.iter().filter(|o| o.tail).collect();
    assert_eq!(tails.len(), 1);
    assert_eq!(tails[0].product, "C");
    assert_eq!(tails[0].spillover_minutes, 4);
}

#[test]
fn duplicate_order_quantity_overflow_is_rejected() {
    let mut v: serde_json::Value = serde_json::from_str(&berlin_json()).unwrap();
    v["orders"] = serde_json::json!([
        { "product": "A", "quantity": u64::MAX },
        { "product": "A", "quantity": 1 }
    ]);
    v["sequence"] = serde_json::json!(["A"]);
    let err = resolve(&serde_json::from_value::<ScheduleInput>(v).unwrap()).unwrap_err();
    assert_eq!(err.code, ErrorCode::ArithmeticOverflow);
}

#[test]
fn large_buffer_thresholds_do_not_overflow() {
    assert_eq!(buffer_color(1, i64::MAX), BufferColor::Green);
    assert_eq!(buffer_color(i64::MAX, i64::MAX), BufferColor::Red);
}

#[test]
fn paused_unit_reports_working_and_elapsed_minutes() {
    let json = r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "time_buffer_minutes": 100,
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "reason_codes": [ { "code": "PM-01", "category": "planned" } ],
      "downtime": [
        { "resource": "Mill", "start": "2026-01-05T09:00:00", "end": "2026-01-05T09:30:00", "reason": "PM-01", "category": "planned" }
      ],
      "products": [ { "name": "A", "route": [ { "resource": "Mill", "minutes": 90 } ] } ],
      "orders": [ { "product": "A", "quantity": 1 } ]
    }"#;
    let resolved = resolve_json(json).unwrap();
    let out = schedule(&resolved).unwrap();
    assert_eq!(out.drum.operations.len(), 1);
    let op = &out.drum.operations[0];
    assert_eq!(op.segments.len(), 2);
    assert_eq!(bobbin_works::interval::total_minutes(&op.segments), 90);
    assert_eq!(out.capacity[0].scheduled_minutes, 90);
    assert_eq!(out.released.len(), 1);
    assert_eq!(out.released[0].quantity, 1);
    assert_eq!(out.released[0].elapsed_minutes, 120);
    assert_eq!(out.released[0].buffer_color, BufferColor::Black);
}

#[test]
fn released_and_deferred_quantities_conserve_orders() {
    let resolved =
        resolve(&serde_json::from_str::<ScheduleInput>(&berlin_json()).unwrap()).unwrap();
    let out = schedule(&resolved).unwrap();
    for (product, ordered) in &resolved.orders {
        let released: u64 = out
            .released
            .iter()
            .filter(|batch| &batch.product == product)
            .map(|batch| batch.quantity)
            .sum();
        let deferred: u64 = out
            .deferred
            .iter()
            .filter(|batch| &batch.product == product)
            .map(|batch| batch.quantity)
            .sum();
        assert_eq!(released + deferred, *ordered, "product {product}");
    }
}

#[test]
fn zero_capacity_schedule_defers_all_work_without_a_ratio() {
    let json = r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Drill"] } ],
      "resources": ["Mill", "Drill"],
      "products": [ { "name": "A", "route": [ { "resource": "Mill", "minutes": 20 } ] } ],
      "orders": [ { "product": "A", "quantity": 2 } ]
    }"#;
    let resolved = resolve_json(json).unwrap();
    let out = schedule(&resolved).unwrap();
    assert_eq!(out.bottleneck.as_deref(), Some("Mill"));
    assert_eq!(out.shortfall_minutes, 40);
    assert!(out.drum.operations.is_empty());
    assert_eq!(out.deferred[0].quantity, 2);
    assert_eq!(out.deferred[0].minutes, 40);
    assert_eq!(out.capacity[0].demand_utilization, None);
    assert_eq!(out.capacity[0].actual_utilization, None);
}

#[test]
fn recurring_deferred_date_can_be_a_saturday() {
    let json = berlin_json().replace("2026-01-05", "2026-01-09");
    let resolved = resolve_json(&json).unwrap();
    let out = schedule(&resolved).unwrap();
    assert_eq!(
        out.deferred[0].next_production_date,
        chrono::NaiveDate::from_ymd_opt(2026, 1, 10)
    );
}

#[test]
fn adjacent_downtime_is_order_independent() {
    let stops = serde_json::json!([
        { "resource": "Mill", "start": "2026-01-05T09:00:00", "end": "2026-01-05T09:30:00", "reason": "PM-01", "category": "planned" },
        { "resource": "Mill", "start": "2026-01-05T09:30:00", "end": "2026-01-05T10:00:00", "reason": "PM-01", "category": "planned" }
    ]);
    let mut forward: serde_json::Value = serde_json::from_str(&berlin_json()).unwrap();
    forward["downtime"] = stops.clone();
    let mut reversed = forward.clone();
    reversed["downtime"] =
        serde_json::Value::Array(stops.as_array().unwrap().iter().rev().cloned().collect());
    for input in [forward, reversed] {
        let resolved = resolve(&serde_json::from_value::<ScheduleInput>(input).unwrap()).unwrap();
        let rows = bobbin_works::capacity::capacity(&resolved).unwrap();
        assert_eq!(rows[0].available_minutes, 420);
    }
}
