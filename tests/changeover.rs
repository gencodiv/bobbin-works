//! Sequence-dependent changeover (setup) matrix: hand-traced acceptance,
//! downstream transitions, defaults, and failure paths. Exercised through the
//! public `resolve` / `capacity` / `schedule` surface and the JSON report.

use bobbin_works::model::{ChangeoverEntry, ChangeoverInput};
use bobbin_works::{resolve, schedule, ErrorCode, ScheduleInput};
use chrono::{TimeZone, Utc};

fn resolve_json(json: &str) -> Result<bobbin_works::model::Resolved, bobbin_works::BobbinError> {
    let input: ScheduleInput = serde_json::from_str(json).unwrap();
    resolve(&input)
}

fn at(h: u32, m: u32, s: u32) -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 5, h, m, s).unwrap()
}

fn segment_seconds(segments: &[bobbin_works::interval::Interval]) -> i64 {
    segments
        .iter()
        .map(|i| (i.end - i.start).num_seconds())
        .sum()
}

/// The canonical changeover fixture: one Mill, EARLY 08:00-10:00 and LATE
/// 11:00-13:00, downtime 09:00-09:30, A 30 min then B 60 min, A->B setup 120.
fn changeover_fixture() -> String {
    include_str!("../examples/changeover.json").to_string()
}

#[test]
fn hand_traced_changeover_spans_downtime_and_shift_boundary() {
    let resolved = resolve_json(&changeover_fixture()).unwrap();
    let out = schedule(&resolved).unwrap();

    // Available = (120 - 30 downtime) + 120 = 210. Run demand 90, setup 120.
    let mill = out.capacity.iter().find(|r| r.resource == "Mill").unwrap();
    assert_eq!(mill.available_minutes, 210);
    assert_eq!(mill.demand_minutes, 90);
    assert_eq!(mill.setup_demand_minutes, 120);
    assert_eq!(mill.scheduled_minutes, 90);
    assert_eq!(mill.scheduled_setup_minutes, 120);
    assert!(mill.is_bottleneck);
    assert_eq!(mill.actual_utilization, Some(1.0));
    assert_eq!(out.bottleneck.as_deref(), Some("Mill"));
    assert_eq!(out.shortfall_minutes, 0);

    // Minute-by-minute trace:
    //   08:00-08:30 A run (30)
    //   08:30-09:00 setup seg 1 (30)
    //   09:00-09:30 downtime pause
    //   09:30-10:00 setup seg 2 (30)
    //   10:00-11:00 shift-gap pause
    //   11:00-12:00 setup seg 3 (60)
    //   12:00-13:00 B run (60)
    let ops = &out.drum.operations;
    assert_eq!(ops.len(), 2);
    assert_eq!(ops[0].product, "A");
    assert_eq!(ops[0].start, at(8, 0, 0));
    assert_eq!(ops[0].end, at(8, 30, 0));
    assert_eq!(ops[1].product, "B");
    assert_eq!(ops[1].start, at(12, 0, 0));
    assert_eq!(ops[1].end, at(13, 0, 0));

    let setups = &out.drum.setups;
    assert_eq!(setups.len(), 1);
    let s = &setups[0];
    assert_eq!(s.from_product, "A");
    assert_eq!(s.to_product, "B");
    assert_eq!(s.setup_minutes, 120);
    assert_eq!(s.start, at(8, 30, 0));
    assert_eq!(s.end, at(12, 0, 0));
    assert!(!s.tail);
    assert_eq!(s.segments.len(), 3);
    assert_eq!(s.segments[0].start, at(8, 30, 0));
    assert_eq!(s.segments[0].end, at(9, 0, 0));
    assert_eq!(s.segments[1].start, at(9, 30, 0));
    assert_eq!(s.segments[1].end, at(10, 0, 0));
    assert_eq!(s.segments[2].start, at(11, 0, 0));
    assert_eq!(s.segments[2].end, at(12, 0, 0));
    assert_eq!(segment_seconds(&s.segments), 120 * 60);

    // Reconciliation: setup + run + downtime + shift gap = full shift span.
    // 120 + 90 + 30 + 60 = 300 = 08:00 -> 13:00.
    assert_eq!(
        mill.scheduled_setup_minutes + mill.scheduled_minutes + 30 + 60,
        (at(13, 0, 0) - at(8, 0, 0)).num_minutes()
    );
    // Scheduled work (run + setup) exactly fills available capacity.
    assert_eq!(
        mill.scheduled_minutes + mill.scheduled_setup_minutes,
        mill.available_minutes
    );

    // Both units released, nothing deferred.
    assert_eq!(out.released.len(), 2);
    assert!(out.deferred.is_empty());

    // The JSON report carries setup separately from run.
    let v: serde_json::Value = serde_json::from_str(&bobbin_works::report::json(&out)).unwrap();
    let mill_json = v["capacity"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["resource"] == "Mill")
        .unwrap();
    assert_eq!(mill_json["demand_minutes"], 90);
    assert_eq!(mill_json["setup_demand_minutes"], 120);
    assert_eq!(mill_json["scheduled_minutes"], 90);
    assert_eq!(mill_json["scheduled_setup_minutes"], 120);
    assert_eq!(v["drum"]["setups"][0]["setup_minutes"], 120);
    assert_eq!(v["drum"]["setups"][0]["from_product"], "A");
    assert_eq!(v["drum"]["setups"][0]["to_product"], "B");
}

#[test]
fn absent_changeovers_keep_berlin_byte_identical() {
    let base = include_str!("../examples/berlin.json");
    let mut with_empty: serde_json::Value = serde_json::from_str(base).unwrap();
    with_empty["changeovers"] = serde_json::json!({ "entries": [] });

    let base_out = schedule(&resolve_json(base).unwrap()).unwrap();
    let empty_out = schedule(&resolve_json(&with_empty.to_string()).unwrap()).unwrap();

    let base_json = bobbin_works::report::json(&base_out);
    let empty_json = bobbin_works::report::json(&empty_out);
    assert_eq!(base_json, empty_json);
    // No setup fields leak into an unchanged schedule.
    assert!(!base_json.contains("setup_demand_minutes"));
    assert!(!base_json.contains("scheduled_setup_minutes"));
    assert!(!base_json.contains("\"setups\""));
}

/// Mill, Drill, Assemble 08:00-16:00 UTC. A(Mill5,Drill2,Assemble1),
/// B(Mill5,Drill3,Assemble1), C(Mill5,Assemble2). A->B 10, B->C 5.
fn downstream_fixture() -> String {
    r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill", "Drill", "Assemble"] } ],
      "resources": ["Mill", "Drill", "Assemble"],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 5 }, { "resource": "Drill", "minutes": 2 }, { "resource": "Assemble", "minutes": 1 } ] },
        { "name": "B", "route": [ { "resource": "Mill", "minutes": 5 }, { "resource": "Drill", "minutes": 3 }, { "resource": "Assemble", "minutes": 1 } ] },
        { "name": "C", "route": [ { "resource": "Mill", "minutes": 5 }, { "resource": "Assemble", "minutes": 2 } ] }
      ],
      "orders": [ { "product": "A", "quantity": 1 }, { "product": "B", "quantity": 1 }, { "product": "C", "quantity": 1 } ],
      "sequence": ["A", "B", "C"],
      "changeovers": { "entries": [
        { "from_product": "A", "to_product": "B", "setup_minutes": 10 },
        { "from_product": "B", "to_product": "C", "setup_minutes": 5 }
      ] }
    }"#.to_string()
}

#[test]
fn downstream_changeover_filters_transitions_per_resource() {
    let resolved = resolve_json(&downstream_fixture()).unwrap();
    let out = schedule(&resolved).unwrap();

    // Setup demand follows the products each resource actually visits:
    // Mill sees A,B,C (10+5=15); Drill sees A,B (10); Assemble sees A,B,C (15).
    let cap = |r: &str| out.capacity.iter().find(|c| c.resource == r).unwrap();
    assert_eq!(cap("Mill").setup_demand_minutes, 15);
    assert_eq!(cap("Drill").setup_demand_minutes, 10);
    assert_eq!(cap("Assemble").setup_demand_minutes, 15);
    assert_eq!(cap("Mill").scheduled_setup_minutes, 15);
    assert_eq!(cap("Drill").scheduled_setup_minutes, 10);
    assert_eq!(cap("Assemble").scheduled_setup_minutes, 15);

    // Drill: A runs 08:05-08:07; setup A->B waits for the Mill B finish (08:20)
    // then runs 08:20-08:30; B runs 08:30-08:33.
    let drill = out
        .downstream
        .iter()
        .find(|t| t.resource == "Drill")
        .unwrap();
    assert_eq!(drill.setups.len(), 1);
    assert_eq!(drill.setups[0].from_product, "A");
    assert_eq!(drill.setups[0].to_product, "B");
    assert_eq!(drill.setups[0].start, at(8, 20, 0));
    assert_eq!(drill.setups[0].end, at(8, 30, 0));
    assert_eq!(drill.setups[0].setup_minutes, 10);
    assert_eq!(drill.operations[1].start, at(8, 30, 0));
    assert_eq!(drill.operations[1].end, at(8, 33, 0));

    // Assemble: setup A->B 08:33-08:43, B->C 08:44-08:49.
    let assemble = out
        .downstream
        .iter()
        .find(|t| t.resource == "Assemble")
        .unwrap();
    assert_eq!(assemble.setups.len(), 2);
    assert_eq!(assemble.setups[0].start, at(8, 33, 0));
    assert_eq!(assemble.setups[0].end, at(8, 43, 0));
    assert_eq!(assemble.setups[1].from_product, "B");
    assert_eq!(assemble.setups[1].to_product, "C");
    assert_eq!(assemble.setups[1].start, at(8, 44, 0));
    assert_eq!(assemble.setups[1].end, at(8, 49, 0));
    assert_eq!(assemble.operations[2].start, at(8, 49, 0));
    assert_eq!(assemble.operations[2].end, at(8, 51, 0));

    // No resource constrains (all loads well under 480).
    assert!(out.bottleneck.is_none());
}

#[test]
fn default_changeover_applies_to_unlisted_transitions() {
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 10 } ] },
        { "name": "B", "route": [ { "resource": "Mill", "minutes": 10 } ] },
        { "name": "C", "route": [ { "resource": "Mill", "minutes": 10 } ] }
      ],
      "orders": [ { "product": "A", "quantity": 1 }, { "product": "B", "quantity": 1 }, { "product": "C", "quantity": 1 } ],
      "sequence": ["A", "B", "C"],
      "changeovers": { "default_changeover_minutes": 10, "entries": [
        { "from_product": "A", "to_product": "B", "setup_minutes": 20 }
      ] }
    }"#;
    let out = schedule(&resolve_json(json).unwrap()).unwrap();
    let mill = out.capacity.iter().find(|r| r.resource == "Mill").unwrap();
    assert_eq!(mill.setup_demand_minutes, 30); // A->B 20 + B->C default 10
    assert_eq!(out.drum.setups.len(), 2);
    assert_eq!(out.drum.setups[0].setup_minutes, 20);
    assert_eq!(out.drum.setups[0].start, at(8, 10, 0));
    assert_eq!(out.drum.setups[0].end, at(8, 30, 0));
    assert_eq!(out.drum.setups[1].setup_minutes, 10);
    assert_eq!(out.drum.setups[1].start, at(8, 40, 0));
    assert_eq!(out.drum.setups[1].end, at(8, 50, 0));
    assert_eq!(out.drum.operations[2].start, at(8, 50, 0));
}

#[test]
fn directional_matrix_only_matches_listed_direction() {
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 10 } ] },
        { "name": "B", "route": [ { "resource": "Mill", "minutes": 10 } ] }
      ],
      "orders": [ { "product": "A", "quantity": 1 }, { "product": "B", "quantity": 1 } ],
      "sequence": ["B", "A"],
      "changeovers": { "entries": [ { "from_product": "A", "to_product": "B", "setup_minutes": 15 } ] }
    }"#;
    let out = schedule(&resolve_json(json).unwrap()).unwrap();
    let mill = out.capacity.iter().find(|r| r.resource == "Mill").unwrap();
    assert_eq!(mill.setup_demand_minutes, 0);
    assert!(out.drum.setups.is_empty());
    assert_eq!(out.drum.operations[1].start, at(8, 10, 0));
}

#[test]
fn incomplete_setup_defers_product_whole() {
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "09:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 30 } ] },
        { "name": "B", "route": [ { "resource": "Mill", "minutes": 10 } ] }
      ],
      "orders": [ { "product": "A", "quantity": 1 }, { "product": "B", "quantity": 1 } ],
      "sequence": ["A", "B"],
      "changeovers": { "entries": [ { "from_product": "A", "to_product": "B", "setup_minutes": 60 } ] }
    }"#;
    let out = schedule(&resolve_json(json).unwrap()).unwrap();
    // A runs 08:00-08:30; only 30 min remain but setup needs 60, so B defers.
    assert_eq!(out.drum.operations.len(), 1);
    assert_eq!(out.drum.operations[0].product, "A");
    assert!(out.drum.setups.is_empty());
    assert_eq!(out.released.len(), 1);
    assert_eq!(out.deferred.len(), 1);
    assert_eq!(out.deferred[0].product, "B");
    assert_eq!(out.deferred[0].quantity, 1);
    assert_eq!(out.deferred[0].minutes, 10);
    assert_eq!(
        out.deferred[0].next_production_date,
        chrono::NaiveDate::from_ymd_opt(2026, 1, 6)
    );
    // Demand load = run 40 + setup 60 = 100 vs available 60 -> shortfall 40.
    assert_eq!(out.shortfall_minutes, 40);
    assert_eq!(out.bottleneck.as_deref(), Some("Mill"));
}

#[test]
fn fractional_changeover_quantized_to_seconds() {
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 10 } ] },
        { "name": "B", "route": [ { "resource": "Mill", "minutes": 10 } ] }
      ],
      "orders": [ { "product": "A", "quantity": 1 }, { "product": "B", "quantity": 1 } ],
      "sequence": ["A", "B"],
      "changeovers": { "entries": [ { "from_product": "A", "to_product": "B", "setup_minutes": 0.5 } ] }
    }"#;
    let out = schedule(&resolve_json(json).unwrap()).unwrap();
    let s = &out.drum.setups[0];
    assert_eq!(segment_seconds(&s.segments), 30);
    assert_eq!(s.start, at(8, 10, 0));
    assert_eq!(s.end, at(8, 10, 30));
    // The minute counter truncates at the aggregate like every other counter.
    assert_eq!(s.setup_minutes, 0);
    assert_eq!(out.drum.operations[1].start, at(8, 10, 30));
}

#[test]
fn zero_entry_overrides_default() {
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 10 } ] },
        { "name": "B", "route": [ { "resource": "Mill", "minutes": 10 } ] }
      ],
      "orders": [ { "product": "A", "quantity": 1 }, { "product": "B", "quantity": 1 } ],
      "sequence": ["A", "B"],
      "changeovers": { "default_changeover_minutes": 10, "entries": [
        { "from_product": "A", "to_product": "B", "setup_minutes": 0 }
      ] }
    }"#;
    let out = schedule(&resolve_json(json).unwrap()).unwrap();
    assert!(out.drum.setups.is_empty());
    assert_eq!(out.capacity[0].setup_demand_minutes, 0);
}

#[test]
fn style_aliases_are_accepted() {
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 10 } ] },
        { "name": "B", "route": [ { "resource": "Mill", "minutes": 10 } ] }
      ],
      "orders": [ { "product": "A", "quantity": 1 }, { "product": "B", "quantity": 1 } ],
      "sequence": ["A", "B"],
      "changeovers": { "entries": [ { "from_style": "A", "to_style": "B", "setup_minutes": 15 } ] }
    }"#;
    let out = schedule(&resolve_json(json).unwrap()).unwrap();
    assert_eq!(out.drum.setups.len(), 1);
    assert_eq!(out.drum.setups[0].setup_minutes, 15);
}

fn two_product_base() -> serde_json::Value {
    serde_json::json!({
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 10 } ] },
        { "name": "B", "route": [ { "resource": "Mill", "minutes": 10 } ] }
      ],
      "orders": [ { "product": "A", "quantity": 1 }, { "product": "B", "quantity": 1 } ],
      "sequence": ["A", "B"]
    })
}

#[test]
fn negative_changeover_rejected() {
    let mut v = two_product_base();
    v["changeovers"] = serde_json::json!({ "entries": [
        { "from_product": "A", "to_product": "B", "setup_minutes": -5 }
    ] });
    let err = resolve_json(&v.to_string()).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(err.message.contains("non-negative"), "{}", err.message);
}

/// A finite two-product input model for injecting non-finite durations.
fn base_input() -> ScheduleInput {
    serde_json::from_str(
        r#"{
          "site": { "name": "X", "zone": "UTC" },
          "production_dates": ["2026-01-05"],
          "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
          "resources": ["Mill"],
          "products": [
            { "name": "A", "route": [ { "resource": "Mill", "minutes": 10 } ] },
            { "name": "B", "route": [ { "resource": "Mill", "minutes": 10 } ] }
          ],
          "orders": [ { "product": "A", "quantity": 1 }, { "product": "B", "quantity": 1 } ],
          "sequence": ["A", "B"]
        }"#,
    )
    .unwrap()
}

#[test]
fn non_finite_changeover_rejected() {
    // The boundary rejects infinity and NaN constructed programmatically (a
    // library caller can build these even though JSON literals cannot carry
    // them; see non_finite_json_literal_rejected_at_parse).
    for bad in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        let mut input = base_input();
        input.changeovers = Some(ChangeoverInput {
            entries: vec![ChangeoverEntry {
                from_product: "A".into(),
                to_product: "B".into(),
                setup_minutes: bad,
            }],
            default_changeover_minutes: None,
            strict: true,
        });
        let err = resolve(&input).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidInput);
        assert!(err.message.contains("finite"), "{}", err.message);
    }
}

#[test]
fn non_finite_default_rejected() {
    for bad in [f64::INFINITY, f64::NAN] {
        let mut input = base_input();
        input.changeovers = Some(ChangeoverInput {
            entries: vec![],
            default_changeover_minutes: Some(bad),
            strict: true,
        });
        let err = resolve(&input).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidInput);
        assert!(err.message.contains("finite"), "{}", err.message);
    }
}

#[test]
fn non_finite_json_literal_rejected_at_parse() {
    // A JSON float literal that overflows f64 (1e999) is rejected by the
    // parser before resolution, so it can never reach the schedule.
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill"] } ],
      "resources": ["Mill"],
      "products": [
        { "name": "A", "route": [ { "resource": "Mill", "minutes": 10 } ] },
        { "name": "B", "route": [ { "resource": "Mill", "minutes": 10 } ] }
      ],
      "orders": [ { "product": "A", "quantity": 1 }, { "product": "B", "quantity": 1 } ],
      "sequence": ["A", "B"],
      "changeovers": { "entries": [ { "from_product": "A", "to_product": "B", "setup_minutes": 1e999 } ] }
    }"#;
    assert!(serde_json::from_str::<ScheduleInput>(json).is_err());
}

#[test]
fn changeover_overflow_rejected() {
    let mut v = two_product_base();
    v["changeovers"] = serde_json::json!({ "entries": [
        { "from_product": "A", "to_product": "B", "setup_minutes": 1e18 }
    ] });
    let err = resolve_json(&v.to_string()).unwrap_err();
    assert_eq!(err.code, ErrorCode::ArithmeticOverflow);
}

#[test]
fn unknown_product_strict_rejected() {
    let mut v = two_product_base();
    v["changeovers"] = serde_json::json!({ "entries": [
        { "from_product": "A", "to_product": "Z", "setup_minutes": 5 }
    ] });
    let err = resolve_json(&v.to_string()).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(
        err.message.contains("unknown product 'Z'"),
        "{}",
        err.message
    );
}

#[test]
fn unknown_product_non_strict_ignored() {
    let mut v = two_product_base();
    v["changeovers"] = serde_json::json!({ "strict": false, "entries": [
        { "from_product": "A", "to_product": "Z", "setup_minutes": 5 },
        { "from_product": "A", "to_product": "B", "setup_minutes": 7 }
    ] });
    let out = schedule(&resolve_json(&v.to_string()).unwrap()).unwrap();
    assert_eq!(out.drum.setups.len(), 1);
    assert_eq!(out.drum.setups[0].setup_minutes, 7);
}

#[test]
fn duplicate_changeover_rejected() {
    let mut v = two_product_base();
    v["changeovers"] = serde_json::json!({ "entries": [
        { "from_product": "A", "to_product": "B", "setup_minutes": 5 },
        { "from_product": "A", "to_product": "B", "setup_minutes": 8 }
    ] });
    let err = resolve_json(&v.to_string()).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(
        err.message.contains("duplicate changeover"),
        "{}",
        err.message
    );
}
