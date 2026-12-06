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

/// Mill bottleneck with a huge Drill step; the other order carries a huge Mill
/// step. The downstream tail arithmetic must be checked, never a panic.
fn overflow_fixture(drill_minutes: u64) -> String {
    format!(
        r#"{{
      "site": {{ "name": "Berlin", "zone": "Europe/Berlin" }},
      "production_dates": ["2026-01-05"],
      "shifts": [ {{ "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill", "Drill"] }} ],
      "resources": ["Mill", "Drill"],
      "products": [
        {{ "name": "A", "route": [ {{ "resource": "Mill", "minutes": 1 }}, {{ "resource": "Drill", "minutes": {drill_minutes} }} ] }},
        {{ "name": "B", "route": [ {{ "resource": "Mill", "minutes": 9000000000000000000 }}, {{ "resource": "Drill", "minutes": 1 }} ] }}
      ],
      "orders": [ {{ "product": "A", "quantity": 1 }}, {{ "product": "B", "quantity": 1 }} ],
      "sequence": ["A", "B"]
    }}"#
    )
}

#[test]
fn huge_downstream_tail_is_checked_overflow_not_panic() {
    // 10^12 and 10^15 minute Drill steps overflow the timestamp range; the
    // error must be ArithmeticOverflow in both debug and release builds.
    for drill_minutes in [1_000_000_000_000_u64, 1_000_000_000_000_000_u64] {
        let resolved = resolve_json(&overflow_fixture(drill_minutes)).unwrap();
        let err = schedule(&resolved).unwrap_err();
        assert_eq!(
            err.code,
            ErrorCode::ArithmeticOverflow,
            "drill_minutes={drill_minutes}: {err}"
        );
    }
}

#[test]
fn out_of_bounds_duration_is_checked_overflow_not_panic() {
    // 10^18 minutes exceeds even TimeDelta::minutes; same checked error.
    let resolved = resolve_json(&overflow_fixture(1_000_000_000_000_000_000)).unwrap();
    let err = schedule(&resolved).unwrap_err();
    assert_eq!(err.code, ErrorCode::ArithmeticOverflow, "{err}");
}

/// Mill and Drill 08:00-16:00, Drill down 15:00-16:00, 8 units Mill 60 -> Drill 30.
fn shift_end_downtime_fixture() -> String {
    r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill", "Drill"] } ],
      "resources": ["Mill", "Drill"],
      "reason_codes": [ { "code": "PM-01", "category": "planned" } ],
      "downtime": [
        { "resource": "Drill", "start": "2026-01-05T15:00:00", "end": "2026-01-05T16:00:00", "reason": "PM-01", "category": "planned" }
      ],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 60 }, { "resource": "Drill", "minutes": 30 } ] }
      ],
      "orders": [ { "product": "A", "quantity": 8 } ],
      "sequence": ["A"]
    }"#
    .to_string()
}

fn berlin_local(h: u32, m: u32) -> chrono::DateTime<chrono::Utc> {
    // 2026-01-05, Europe/Berlin is UTC+1 with no daylight saving.
    let naive = chrono::NaiveDate::from_ymd_opt(2026, 1, 5)
        .unwrap()
        .and_hms_opt(h, m, 0)
        .unwrap();
    let tz: chrono_tz::Tz = "Europe/Berlin".parse().unwrap();
    use chrono::TimeZone;
    match tz.from_local_datetime(&naive) {
        chrono::LocalResult::Single(dt) => dt.with_timezone(&chrono::Utc),
        other => panic!("expected single local time, got {:?}", other),
    }
}

#[test]
fn tail_respects_shift_end_and_declared_downtime() {
    let resolved = resolve_json(&shift_end_downtime_fixture()).unwrap();
    let out = schedule(&resolved).unwrap();
    assert_eq!(out.bottleneck.as_deref(), Some("Mill"));

    let drill = out
        .downstream
        .iter()
        .find(|t| t.resource == "Drill")
        .unwrap();
    let dt_start = berlin_local(15, 0);
    let dt_end = berlin_local(16, 0);
    let shift_end = dt_end;

    // No Drill segment may intersect the declared downtime, and every tail
    // starts no earlier than the resource's actual shift end.
    for op in &drill.operations {
        for seg in &op.segments {
            assert!(
                seg.end <= dt_start || seg.start >= dt_end,
                "Drill segment intersects downtime: {:?}",
                seg
            );
        }
        if op.tail {
            let tail = op.segments.last().unwrap();
            assert!(
                tail.start >= shift_end,
                "tail starts before the shift end: {:?}",
                op
            );
            // Reported spillover is the work minutes beyond the calendar and
            // matches the tail segment's duration and end instant.
            assert_eq!(op.spillover_minutes, tail.minutes(), "{:?}", op);
            assert_eq!(
                op.end,
                tail.start + chrono::Duration::minutes(op.spillover_minutes),
                "{:?}",
                op
            );
        }
    }

    // Units 7 and 8 cannot fit inside the calendar: unit 7 waits out the
    // downtime and starts at the 16:00 shift end; unit 8 follows in
    // precedence order.
    let u7 = drill.operations.iter().find(|o| o.unit == 7).unwrap();
    assert!(u7.tail);
    assert_eq!(u7.segments.len(), 1);
    assert_eq!(u7.start, berlin_local(16, 0));
    assert_eq!(u7.end, berlin_local(16, 30));
    assert_eq!(u7.spillover_minutes, 30);
    let u8 = drill.operations.iter().find(|o| o.unit == 8).unwrap();
    assert!(u8.tail);
    assert_eq!(u8.start, berlin_local(16, 30));
    assert_eq!(u8.end, berlin_local(17, 0));
    assert_eq!(u8.spillover_minutes, 30);

    // Precedence: each Drill operation starts no earlier than its unit's Mill
    // finish, and Drill operations do not overlap.
    let mill = &out.drum;
    for unit in 1..=8_u64 {
        let m = mill.operations.iter().find(|o| o.unit == unit).unwrap();
        let d = drill.operations.iter().find(|o| o.unit == unit).unwrap();
        assert!(
            d.start >= m.end,
            "unit {unit} Drill starts before Mill finish"
        );
    }
    for w in drill.operations.windows(2) {
        assert!(w[0].end <= w[1].start, "Drill operations overlap");
    }

    // All 8 units x 30 minutes of Drill work are accounted for.
    let total: i64 = drill
        .operations
        .iter()
        .map(|o| bobbin_works::interval::total_minutes(&o.segments))
        .sum();
    assert_eq!(total, 240);
}

/// Overnight fixture: 96 units of A, Mill 5 -> Drill 6, on 2026-01-05/06.
fn overnight_fixture() -> String {
    r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05", "2026-01-06"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill", "Drill"] } ],
      "resources": ["Mill", "Drill"],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 5 }, { "resource": "Drill", "minutes": 6 } ] }
      ],
      "orders": [ { "product": "A", "quantity": 96 } ],
      "sequence": ["A"]
    }"#
    .to_string()
}

#[test]
fn human_and_json_scheduled_minutes_match_summed_segments() {
    let resolved = resolve_json(&overnight_fixture()).unwrap();
    let out = schedule(&resolved).unwrap();
    let drill_cap = out.capacity.iter().find(|r| r.resource == "Drill").unwrap();
    assert_eq!(drill_cap.scheduled_minutes, 576);
    let drill_tl = out
        .downstream
        .iter()
        .find(|t| t.resource == "Drill")
        .unwrap();
    // Independently summed working minutes from the segments.
    let summed: i64 = drill_tl
        .operations
        .iter()
        .map(|o| bobbin_works::interval::total_minutes(&o.segments))
        .sum();
    assert_eq!(summed, 576);

    // The human report shows the same number, not elapsed time with pauses.
    let human = bobbin_works::report::human(&out);
    let drill_line = human
        .lines()
        .find(|l| l.trim_start().starts_with("Drill") && l.contains("demand"))
        .unwrap();
    assert!(drill_line.contains("scheduled   576 min"), "{drill_line}");

    // One Drill operation pauses overnight and is reported as paused.
    let paused = drill_tl
        .operations
        .iter()
        .filter(|o| o.segments.len() > 1)
        .count();
    assert_eq!(paused, 1);
    assert!(drill_line.contains("(1 op(s) paused)"), "{drill_line}");

    // The JSON report carries the same number.
    let json = bobbin_works::report::json(&out);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let drill_json = v["capacity"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["resource"] == "Drill")
        .unwrap();
    assert_eq!(drill_json["scheduled_minutes"], 576);
}

#[test]
fn intra_unit_pause_is_displayed_in_drum_report() {
    // A single 90-minute drum unit paused by a 09:00-09:30 stop must show the
    // pause in the human report.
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
    let human = bobbin_works::report::human(&out);
    assert!(
        human.contains("(pause 09:00-09:30)"),
        "intra-unit pause not displayed: {human}"
    );
}

#[test]
fn subminute_downtime_removes_exact_whole_minutes() {
    // A 30-minute downtime offset by 30 seconds removes exactly 30 minutes of
    // available time: 450, not 449. Minute totals derive from exact instants
    // and truncate only at the aggregate.
    let json = r#"{
      "site": { "name": "Berlin", "zone": "Europe/Berlin" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "reason_codes": [ { "code": "PM-01", "category": "planned" } ],
      "downtime": [
        { "resource": "Mill", "start": "2026-01-05T09:00:30", "end": "2026-01-05T09:30:30", "reason": "PM-01", "category": "planned" }
      ],
      "products": [ { "name": "A", "route": [ { "resource": "Mill", "minutes": 5 } ] } ],
      "orders": [ { "product": "A", "quantity": 1 } ]
    }"#;
    let resolved = resolve_json(json).unwrap();
    let rows = bobbin_works::capacity::capacity(&resolved).unwrap();
    assert_eq!(rows[0].available_minutes, 450);
}

/// Two 9.5-minute downtimes starting at :30 seconds inside a 120-minute shift.
/// Exact available time is 101 minutes; demand is 101 one-minute units.
fn seconds_offset_downtime_fixture() -> String {
    r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "S", "start": "00:00", "end": "02:00", "resources": ["M"] } ],
      "resources": ["M"],
      "reason_codes": [ { "code": "BR", "category": "planned" } ],
      "downtime": [
        { "resource": "M", "start": "2026-01-05T00:10:30", "end": "2026-01-05T00:20:00", "reason": "BR", "category": "planned" },
        { "resource": "M", "start": "2026-01-05T00:40:30", "end": "2026-01-05T00:50:00", "reason": "BR", "category": "planned" }
      ],
      "products": [ { "name": "A", "route": [ { "resource": "M", "minutes": 1 } ] } ],
      "orders": [ { "product": "A", "quantity": 101 } ],
      "sequence": ["A"]
    }"#
    .to_string()
}

#[test]
fn seconds_offset_downtime_defers_nothing_when_shortfall_is_zero() {
    // Capacity aggregates exact instants (101 min available, 101 demanded,
    // shortfall 0), so the drum must place all 101 units. Consumption that
    // truncates each available fragment to whole minutes strands 30 seconds
    // per pause boundary and defers one unit the plant has capacity for.
    let resolved = resolve_json(&seconds_offset_downtime_fixture()).unwrap();
    let out = schedule(&resolved).unwrap();
    let row = out.capacity.iter().find(|r| r.resource == "M").unwrap();
    assert_eq!(row.available_minutes, 101);
    assert_eq!(row.demand_minutes, 101);
    assert_eq!(out.shortfall_minutes, 0);
    assert!(
        out.deferred.is_empty(),
        "shortfall is zero but work deferred: {:?}",
        out.deferred
    );
    assert_eq!(row.scheduled_minutes, 101);
    assert_eq!(out.drum.operations.len(), 101);
}

#[test]
fn seconds_offset_downtime_preserves_instants_across_mid_unit_segments() {
    // The accepted :30-second downtime timestamps survive into the schedule:
    // unit 11 pauses mid-unit at 00:10:30 and resumes at 00:20:00, and every
    // unit's segments sum to exactly 60 seconds of working time.
    use chrono::TimeZone;
    let resolved = resolve_json(&seconds_offset_downtime_fixture()).unwrap();
    let out = schedule(&resolved).unwrap();
    let ops = &out.drum.operations;
    assert_eq!(ops.len(), 101);
    for op in ops {
        let secs: i64 = op
            .segments
            .iter()
            .map(|s| (s.end - s.start).num_seconds())
            .sum();
        assert_eq!(secs, 60, "unit {} must work exactly 60 seconds", op.unit);
    }
    let split = ops
        .iter()
        .find(|o| o.segments.len() == 2)
        .expect("one unit pauses mid-unit across the first downtime");
    assert_eq!(split.unit, 11);
    assert_eq!(
        split.segments[0].end,
        chrono::Utc.with_ymd_and_hms(2026, 1, 5, 0, 10, 30).unwrap(),
        "the pause boundary keeps the accepted :30-second instant"
    );
    assert_eq!(
        split.segments[1].start,
        chrono::Utc.with_ymd_and_hms(2026, 1, 5, 0, 20, 0).unwrap()
    );
    // The final unit finishes exactly at the shift end: 101 minutes of work
    // plus 19 minutes of downtime is the whole 120-minute shift.
    let last = ops.last().unwrap();
    assert_eq!(
        last.end,
        chrono::Utc.with_ymd_and_hms(2026, 1, 5, 2, 0, 0).unwrap()
    );
}

/// One 60-minute shift with drum (M) and downstream (Z) availability each
/// fragmented into pieces totaling exactly 220 seconds by second-precision
/// downtime. Drum demand is 4 one-minute units; 220 seconds fits 3.
fn fragmented_220_seconds_fixture() -> String {
    r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "S", "start": "00:00", "end": "01:00", "resources": ["M", "Z"] } ],
      "resources": ["M", "Z"],
      "reason_codes": [ { "code": "BR", "category": "planned" } ],
      "downtime": [
        { "resource": "M", "start": "2026-01-05T00:01:00", "end": "2026-01-05T00:02:30", "reason": "BR", "category": "planned" },
        { "resource": "M", "start": "2026-01-05T00:04:10", "end": "2026-01-05T00:05:20", "reason": "BR", "category": "planned" },
        { "resource": "M", "start": "2026-01-05T00:06:20", "end": "2026-01-05T01:00:00", "reason": "BR", "category": "planned" },
        { "resource": "Z", "start": "2026-01-05T00:00:00", "end": "2026-01-05T00:00:40", "reason": "BR", "category": "planned" },
        { "resource": "Z", "start": "2026-01-05T00:01:20", "end": "2026-01-05T00:03:00", "reason": "BR", "category": "planned" },
        { "resource": "Z", "start": "2026-01-05T00:04:40", "end": "2026-01-05T00:05:00", "reason": "BR", "category": "planned" },
        { "resource": "Z", "start": "2026-01-05T00:06:20", "end": "2026-01-05T01:00:00", "reason": "BR", "category": "planned" }
      ],
      "products": [ { "name": "A", "route": [ { "resource": "M", "minutes": 1 }, { "resource": "Z", "minutes": 1 } ] } ],
      "orders": [ { "product": "A", "quantity": 4 } ],
      "sequence": ["A"]
    }"#
    .to_string()
}

fn segment_seconds(op: &bobbin_works::schedule::OperationRecord) -> i64 {
    op.segments
        .iter()
        .map(|s| (s.end - s.start).num_seconds())
        .sum()
}

#[test]
fn fragmented_220_seconds_drum_and_downstream_consume_exactly() {
    use chrono::TimeZone;
    let resolved = resolve_json(&fragmented_220_seconds_fixture()).unwrap();
    let out = schedule(&resolved).unwrap();

    // 220 seconds truncate to 3 whole minutes at the aggregate on both
    // resources; the drum's shortfall is the one unit that cannot fit.
    let m = out.capacity.iter().find(|r| r.resource == "M").unwrap();
    let z = out.capacity.iter().find(|r| r.resource == "Z").unwrap();
    assert_eq!(m.available_minutes, 3);
    assert_eq!(z.available_minutes, 3);
    assert_eq!(out.bottleneck.as_deref(), Some("M"));
    assert_eq!(out.shortfall_minutes, 1);

    // Drum: 3 units released (180 seconds), the 4th deferred whole.
    assert_eq!(out.drum.operations.len(), 3);
    assert_eq!(m.scheduled_minutes, 3);
    assert_eq!(out.deferred.len(), 1);
    assert_eq!(out.deferred[0].quantity, 1);
    assert_eq!(out.deferred[0].minutes, 1);
    // Unit 3 splits mid-unit across the 40-second fragment remainder: it
    // takes [00:03:30, 00:04:10) and resumes [00:05:20, 00:05:40).
    let u3 = &out.drum.operations[2];
    assert_eq!(u3.segments.len(), 2);
    assert_eq!(segment_seconds(u3), 60);
    assert_eq!(
        u3.segments[0].end,
        chrono::Utc.with_ymd_and_hms(2026, 1, 5, 0, 4, 10).unwrap()
    );

    // Downstream: every released unit works exactly 60 seconds against its
    // own fragmented 220 seconds, including across pauses and its tail.
    let z_ops = &out
        .downstream
        .iter()
        .find(|t| t.resource == "Z")
        .unwrap()
        .operations;
    assert_eq!(z_ops.len(), 3);
    for op in z_ops {
        assert_eq!(segment_seconds(op), 60, "unit {} on Z", op.unit);
    }
    // Unit 1 consumes the 20-second remainder of the first fragment after
    // precedence pushes its start to the drum finish, then resumes.
    assert_eq!(z_ops[0].segments.len(), 2);
    assert_eq!(
        z_ops[0].segments[0].start,
        chrono::Utc.with_ymd_and_hms(2026, 1, 5, 0, 1, 0).unwrap()
    );
    // Unit 3 places 40 seconds inside the calendar and spills the remaining
    // 20 seconds into a tail at the shift end; consumed plus tail sum to the
    // full unit duration.
    let z3 = &z_ops[2];
    assert!(z3.tail);
    assert_eq!(
        z3.spillover_minutes, 0,
        "20 seconds truncate at the aggregate"
    );
    assert_eq!(
        z3.segments.last().unwrap().start,
        chrono::Utc.with_ymd_and_hms(2026, 1, 5, 1, 0, 0).unwrap(),
        "the tail starts at the shift end, after all declared downtime"
    );
    assert_eq!(z.scheduled_minutes, 3);
}

#[test]
fn subminute_fragments_stay_consistent_across_a_shift_boundary() {
    use chrono::TimeZone;
    // Two 3-minute shifts. S1 loses 30 seconds to downtime, S2 loses 15.
    // Exact available time is 315 seconds (5.25 minutes, 5 at the aggregate);
    // demand is 5 one-minute units, so the shortfall is zero and every unit
    // must fit, with units pausing mid-unit at the downtime and at the
    // shift boundary itself.
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [
        { "name": "S1", "start": "00:00", "end": "00:03", "resources": ["M"] },
        { "name": "S2", "start": "06:00", "end": "06:03", "resources": ["M"] }
      ],
      "resources": ["M"],
      "reason_codes": [ { "code": "BR", "category": "planned" } ],
      "downtime": [
        { "resource": "M", "start": "2026-01-05T00:01:30", "end": "2026-01-05T00:02:00", "reason": "BR", "category": "planned" },
        { "resource": "M", "start": "2026-01-05T06:00:45", "end": "2026-01-05T06:01:00", "reason": "BR", "category": "planned" }
      ],
      "products": [ { "name": "A", "route": [ { "resource": "M", "minutes": 1 } ] } ],
      "orders": [ { "product": "A", "quantity": 5 } ],
      "sequence": ["A"]
    }"#;
    let resolved = resolve_json(json).unwrap();
    let out = schedule(&resolved).unwrap();
    let m = out.capacity.iter().find(|r| r.resource == "M").unwrap();
    assert_eq!(m.available_minutes, 5);
    assert_eq!(m.demand_minutes, 5);
    assert_eq!(out.shortfall_minutes, 0);
    assert!(out.deferred.is_empty());
    assert_eq!(m.scheduled_minutes, 5);

    let ops = &out.drum.operations;
    assert_eq!(ops.len(), 5);
    for op in ops {
        assert_eq!(segment_seconds(op), 60, "unit {}", op.unit);
    }
    // Unit 3 carries the last 30 seconds of S1 across the boundary into S2:
    // [00:02:30, 00:03:00) then [06:00:00, 06:00:30).
    let u3 = &ops[2];
    assert_eq!(u3.segments.len(), 2);
    assert_eq!(
        u3.segments[0].end,
        chrono::Utc.with_ymd_and_hms(2026, 1, 5, 0, 3, 0).unwrap(),
        "the first segment ends exactly at the S1 shift end"
    );
    assert_eq!(
        u3.segments[1].start,
        chrono::Utc.with_ymd_and_hms(2026, 1, 5, 6, 0, 0).unwrap(),
        "the second segment starts exactly at the S2 shift start"
    );
    // The 5 units consume 300 of the 315 available seconds; the final unit
    // ends 15 seconds before the S2 shift end and nothing defers.
    assert_eq!(
        ops.last().unwrap().end,
        chrono::Utc.with_ymd_and_hms(2026, 1, 5, 6, 2, 45).unwrap()
    );
}

#[test]
fn enormous_drum_unit_is_deferred_whole() {
    for minutes in [307445734561826161_i64, 307445734561825861] {
        let input = serde_json::json!({
            "site": {"name": "Plant", "zone": "UTC"},
            "production_dates": ["2026-01-05"],
            "shifts": [{"name": "Day", "start": "08:00", "end": "16:00", "resources": ["M"]}],
            "resources": ["M"],
            "products": [{"name": "A", "route": [{"resource":"M","minutes": minutes}]}],
            "orders": [{"product":"A","quantity":1}],
            "sequence": ["A"]
        });
        let result = schedule(&resolve_json(&input.to_string()).unwrap()).unwrap();
        assert!(result.released.is_empty());
        assert_eq!(result.deferred[0].minutes, minutes);
        assert_eq!(result.deferred[0].quantity, 1);
    }
}

#[test]
fn subminute_utilization_does_not_falsely_select_a_bottleneck() {
    // Three products through Mill (360 s available) and Drill (255 s available
    // after a 105 s downtime). Drill demand is 3 x 60 s run + two 30 s
    // changeovers = 240 s: 94.1% utilization, strictly feasible. Truncated
    // minute comparison sees 4 >= 4, falsely selects Drill as a saturated
    // bottleneck, and rejects the schedule with UnsupportedTimeline because
    // Drill is not the first operation. Exact seconds must keep Drill a
    // non-bottleneck and the schedule must succeed cleanly.
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [
        { "name": "MILL", "start": "00:00", "end": "00:06", "resources": ["Mill"] },
        { "name": "DRILL", "start": "00:00", "end": "00:06", "resources": ["Drill"] }
      ],
      "resources": ["Mill", "Drill"],
      "reason_codes": [ { "code": "BR", "category": "planned" } ],
      "downtime": [
        { "resource": "Drill", "start": "2026-01-05T00:00:00", "end": "2026-01-05T00:01:45", "reason": "BR", "category": "planned" }
      ],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 1 }, { "resource": "Drill", "minutes": 1 } ] },
        { "name": "B", "route": [ { "resource": "Mill", "minutes": 1 }, { "resource": "Drill", "minutes": 1 } ] },
        { "name": "C", "route": [ { "resource": "Mill", "minutes": 1 }, { "resource": "Drill", "minutes": 1 } ] }
      ],
      "orders": [ { "product": "A", "quantity": 1 }, { "product": "B", "quantity": 1 }, { "product": "C", "quantity": 1 } ],
      "sequence": ["A", "B", "C"],
      "changeovers": { "entries": [
        { "from_product": "A", "to_product": "B", "setup_minutes": 0.5 },
        { "from_product": "B", "to_product": "C", "setup_minutes": 0.5 }
      ] }
    }"#;
    let resolved = resolve_json(json).unwrap();

    // Capacity: Drill is at 240/255, not saturated, despite both truncating
    // to 4 whole minutes.
    let rows = bobbin_works::capacity::capacity(&resolved).unwrap();
    let drill = rows.iter().find(|r| r.resource == "Drill").unwrap();
    assert_eq!(drill.available_minutes, 4); // 255 s truncated for display
    assert_eq!(drill.demand_minutes, 3);
    assert_eq!(drill.setup_demand_minutes, 1); // 60 s truncated for display
    assert!(
        !drill.is_bottleneck,
        "94.1% utilization is not a bottleneck"
    );
    assert_eq!(drill.demand_utilization, Some(240.0 / 255.0));
    assert!(rows.iter().all(|r| !r.is_bottleneck));

    // The schedule succeeds: no UnsupportedTimeline, nothing deferred.
    let out = schedule(&resolved).unwrap();
    assert_eq!(out.bottleneck, None);
    assert_eq!(out.shortfall_minutes, 0);
    assert_eq!(out.drum.resource, "Mill");
    assert_eq!(out.released.len(), 3);
    assert!(out.deferred.is_empty());
    for batch in &out.released {
        assert_eq!(batch.quantity, 1);
    }

    // Every Drill activity fits inside its 255 available seconds.
    let drill_tl = out
        .downstream
        .iter()
        .find(|t| t.resource == "Drill")
        .unwrap();
    assert_eq!(drill_tl.operations.len(), 3);
    assert_eq!(drill_tl.setups.len(), 2);
    for s in &drill_tl.setups {
        assert!(!s.tail);
    }
    let drill_cap = out.capacity.iter().find(|r| r.resource == "Drill").unwrap();
    assert_eq!(drill_cap.scheduled_setup_minutes, 1);
    assert_eq!(drill_cap.actual_utilization, Some(240.0 / 255.0));
}
