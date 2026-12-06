//! Overtime cost vs late-penalty analyzer: the hand-traced worked example,
//! search behavior, and every failure path through the public surface.

use bobbin_works::model::Resolved;
use bobbin_works::{overtime_plan, resolve, ErrorCode, ScheduleInput};
use chrono::{TimeZone, Utc};

fn resolve_value(v: serde_json::Value) -> Resolved {
    resolve(&serde_json::from_value::<ScheduleInput>(v).unwrap()).unwrap()
}

fn example_value() -> serde_json::Value {
    serde_json::from_str(include_str!("../examples/overtime_plan.json")).unwrap()
}

fn utc(day: u32, h: u32, m: u32) -> chrono::DateTime<chrono::Utc> {
    Utc.with_ymd_and_hms(2026, 1, day, h, m, 0).unwrap()
}

#[test]
fn hand_traced_worked_example() {
    // examples/overtime_plan.json, derived by hand (ADR-004 section 9):
    // Sew 20 min x 15 all release on Jan 5 (08:00-13:00). Finish 60 min/unit
    // runs from 08:20; unit 8 splits 15:20-16:00 + Jan 6 08:00-08:20, and the
    // last unit ends Jan 6 15:20. Due Jan 6 12:20 -> 3 h tardy, penalty 120.
    // Extending Jan 5 Finish by 120 min (to 18:00) pulls the tail forward:
    // unit 10 splits 17:20-18:00 + Jan 6 08:00-08:20, last end Jan 6 13:20
    // -> 1 h tardy, penalty 40. Jan 6 needs no extension (work ends 13:20,
    // inside the nominal shift), so it is never granted.
    let plan = overtime_plan(&resolve_value(example_value())).unwrap();

    assert_eq!(plan.baseline.makespan_seconds, 112800); // Jan 5 08:00 -> Jan 6 15:20
    assert_eq!(plan.baseline.total_tardiness_seconds, 10800);
    assert_eq!(plan.baseline.total_late_penalty, 120.0);
    let b = &plan.baseline.orders[0];
    assert_eq!(b.product, "A");
    assert_eq!(b.due_at, Some(utc(6, 12, 20)));
    assert_eq!(b.completion, Some(utc(6, 15, 20)));
    assert_eq!(b.released_quantity, 15);
    assert_eq!(b.deferred_quantity, 0);
    assert_eq!(b.tardiness_seconds, Some(10800));
    assert_eq!(b.late_penalty, Some(120.0));

    assert_eq!(plan.extended.makespan_seconds, 105600); // -> Jan 6 13:20
    assert_eq!(plan.extended.total_tardiness_seconds, 3600);
    assert_eq!(plan.extended.total_late_penalty, 40.0);
    assert_eq!(plan.extended.orders[0].completion, Some(utc(6, 13, 20)));

    assert_eq!(plan.overtime.len(), 1);
    let finish = &plan.overtime[0];
    assert_eq!(finish.resource, "Finish");
    assert_eq!(finish.extensions.len(), 1);
    assert_eq!(
        finish.extensions[0].production_date.to_string(),
        "2026-01-05"
    );
    assert_eq!(finish.extensions[0].minutes, 120);
    assert_eq!(finish.total_overtime_minutes, 120);
    assert_eq!(finish.overtime_hours, 2.0);
    assert_eq!(finish.overtime_cost, 30.0);

    assert_eq!(plan.total_overtime_minutes, 120);
    assert_eq!(plan.total_overtime_cost, 30.0);
    assert_eq!(plan.penalty_saved, 80.0);
    assert_eq!(plan.net_cost_delta, -50.0);
    assert!(plan.verified_minimal);
}

#[test]
fn on_time_baseline_grants_no_overtime() {
    let mut v = example_value();
    v["orders"][0]["due_at"] = serde_json::json!("2026-01-06T18:00:00");
    let plan = overtime_plan(&resolve_value(v)).unwrap();
    assert_eq!(plan.baseline.total_tardiness_seconds, 0);
    assert_eq!(plan.extended.total_tardiness_seconds, 0);
    assert_eq!(
        plan.extended.makespan_seconds,
        plan.baseline.makespan_seconds
    );
    assert_eq!(plan.total_overtime_minutes, 0);
    assert_eq!(plan.total_overtime_cost, 0.0);
    assert_eq!(plan.net_cost_delta, 0.0);
    assert!(plan.verified_minimal);
    assert!(plan.overtime[0].extensions.is_empty());
}

#[test]
fn without_allowances_the_plan_reports_the_baseline_only() {
    let mut v = example_value();
    v.as_object_mut().unwrap().remove("overtime");
    let plan = overtime_plan(&resolve_value(v)).unwrap();
    assert!(plan.overtime.is_empty());
    assert_eq!(plan.extended.total_tardiness_seconds, 10800);
    assert_eq!(
        plan.extended.makespan_seconds,
        plan.baseline.makespan_seconds
    );
    assert_eq!(plan.total_overtime_cost, 0.0);
    assert_eq!(plan.penalty_saved, 0.0);
    assert!(plan.verified_minimal);
}

#[test]
fn zero_cap_is_valid_and_grants_nothing() {
    let mut v = example_value();
    v["overtime"]["resources"][0]["max_overtime_minutes_per_day"] = serde_json::json!(0);
    let plan = overtime_plan(&resolve_value(v)).unwrap();
    assert_eq!(plan.total_overtime_minutes, 0);
    assert_eq!(plan.extended.total_tardiness_seconds, 10800);
    assert!(plan.verified_minimal);
}

#[test]
fn overtime_that_worsens_tardiness_is_not_granted() {
    // One day: Sew 60 min x 10 = 600 > 480, so 8 units release and 2 defer.
    // Finish u8 tails 16:00-16:30; due 16:00 -> 1800 s tardy. Extending Sew
    // would release more units and push the completion later (worse);
    // extending Finish cannot move a contiguous tail. Nothing is granted.
    let v = serde_json::json!({
        "site": { "name": "X", "zone": "UTC" },
        "production_dates": ["2026-01-05"],
        "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00",
                      "resources": ["Sew", "Finish"] } ],
        "resources": ["Sew", "Finish"],
        "products": [ { "name": "A", "route": [
            { "resource": "Sew", "minutes": 60 },
            { "resource": "Finish", "minutes": 30 } ] } ],
        "orders": [ { "product": "A", "quantity": 10,
                       "due_at": "2026-01-05T16:00:00", "late_penalty_per_hour": 10.0 } ],
        "sequence": ["A"],
        "overtime": { "resources": [
            { "resource": "Sew", "max_overtime_minutes_per_day": 120, "overtime_cost_per_hour": 5.0 },
            { "resource": "Finish", "max_overtime_minutes_per_day": 60, "overtime_cost_per_hour": 5.0 }
        ] }
    });
    let plan = overtime_plan(&resolve_value(v)).unwrap();
    let b = &plan.baseline.orders[0];
    assert_eq!(b.released_quantity, 8);
    assert_eq!(b.deferred_quantity, 2);
    assert_eq!(b.completion, Some(utc(5, 16, 30)));
    assert_eq!(b.tardiness_seconds, Some(1800));
    assert_eq!(plan.total_overtime_minutes, 0);
    assert_eq!(plan.extended.total_tardiness_seconds, 1800);
    assert!(plan.verified_minimal);
}

#[test]
fn search_stops_at_zero_tardiness_before_the_cap() {
    // The worked example with transfer bundles of 5 and due Jan 6 15:40.
    // Finish bundles (5 x 60 = 300 min each): b1 09:40-14:40; b2 splits
    // 14:40-16:00 + Jan 6 08:00-11:40; b3 runs Jan 6 11:40-16:00 plus a
    // 40 min tail to 16:40 (baseline completion 16:40, 60 min tardy).
    // Each Jan 5 overtime minute pulls the whole chain one minute earlier;
    // 60 minutes make b3 end Jan 6 15:40 exactly on time, so the search
    // stops at 60 of the 120 capped minutes.
    let mut v = example_value();
    v["orders"][0]["transfer_batch_size"] = serde_json::json!(5);
    v["orders"][0]["due_at"] = serde_json::json!("2026-01-06T15:40:00");
    let plan = overtime_plan(&resolve_value(v)).unwrap();
    assert_eq!(plan.baseline.orders[0].completion, Some(utc(6, 16, 40)));
    assert_eq!(plan.baseline.total_tardiness_seconds, 3600);
    assert_eq!(plan.baseline.total_late_penalty, 40.0);
    assert_eq!(plan.extended.orders[0].completion, Some(utc(6, 15, 40)));
    assert_eq!(plan.extended.total_tardiness_seconds, 0);
    assert_eq!(plan.overtime[0].extensions[0].minutes, 60);
    assert_eq!(plan.total_overtime_cost, 15.0);
    assert_eq!(plan.penalty_saved, 40.0);
    assert_eq!(plan.net_cost_delta, -25.0);
    assert!(plan.verified_minimal);
}

#[test]
fn useless_allowances_stay_empty_and_the_plan_is_deterministic() {
    // Sew already releases everything on Jan 5; a Sew allowance can never
    // improve the objective and must stay ungranted.
    let mut v = example_value();
    v["overtime"]["resources"] = serde_json::json!([
        { "resource": "Sew", "max_overtime_minutes_per_day": 120, "overtime_cost_per_hour": 15.0 },
        { "resource": "Finish", "max_overtime_minutes_per_day": 120, "overtime_cost_per_hour": 15.0 }
    ]);
    let resolved = resolve_value(v);
    let first = overtime_plan(&resolved).unwrap();
    let second = overtime_plan(&resolved).unwrap();
    assert_eq!(
        serde_json::to_value(&first).unwrap(),
        serde_json::to_value(&second).unwrap()
    );
    let sew = first.overtime.iter().find(|r| r.resource == "Sew").unwrap();
    assert!(sew.extensions.is_empty());
    assert_eq!(sew.overtime_cost, 0.0);
    assert_eq!(first.total_overtime_minutes, 120);
    assert_eq!(first.net_cost_delta, -50.0);
}

#[test]
fn orders_without_due_dates_carry_no_tardiness() {
    let mut v = example_value();
    v["orders"][0].as_object_mut().unwrap().remove("due_at");
    v["orders"][0]
        .as_object_mut()
        .unwrap()
        .remove("late_penalty_per_hour");
    let plan = overtime_plan(&resolve_value(v)).unwrap();
    let o = &plan.baseline.orders[0];
    assert_eq!(o.due_at, None);
    assert_eq!(o.tardiness_seconds, None);
    assert_eq!(o.late_penalty, None);
    assert_eq!(o.completion, Some(utc(6, 15, 20)));
    assert_eq!(plan.baseline.total_tardiness_seconds, 0);
    assert_eq!(plan.total_overtime_minutes, 0);
}

// --- Failure paths (validation at the boundary) ---

fn expect_invalid(v: serde_json::Value, needle: &str) {
    let err = resolve(&serde_json::from_value::<ScheduleInput>(v).unwrap()).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput, "{err}");
    assert!(err.message.contains(needle), "{err}");
}

#[test]
fn negative_overtime_cost_is_rejected() {
    let mut v = example_value();
    v["overtime"]["resources"][0]["overtime_cost_per_hour"] = serde_json::json!(-1.0);
    expect_invalid(v, "non-negative");
}

#[test]
fn non_finite_overtime_cost_is_rejected() {
    // A JSON literal that overflows f64 (1e999) is rejected by the parser
    // before resolution; a non-finite value built through the Rust API is
    // rejected at the resolve boundary.
    let text = include_str!("../examples/overtime_plan.json").replace(
        "\"overtime_cost_per_hour\": 15.0",
        "\"overtime_cost_per_hour\": 1e999",
    );
    assert!(serde_json::from_str::<ScheduleInput>(&text).is_err());
    let mut input: ScheduleInput =
        serde_json::from_str(include_str!("../examples/overtime_plan.json")).unwrap();
    input.overtime.as_mut().unwrap().resources[0].overtime_cost_per_hour = f64::INFINITY;
    let err = resolve(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(err.message.contains("finite"), "{err}");
}

#[test]
fn negative_overtime_cap_is_rejected() {
    let mut v = example_value();
    v["overtime"]["resources"][0]["max_overtime_minutes_per_day"] = serde_json::json!(-5);
    expect_invalid(v, "non-negative");
}

#[test]
fn unknown_overtime_resource_is_rejected() {
    let mut v = example_value();
    v["overtime"]["resources"][0]["resource"] = serde_json::json!("Ghost");
    expect_invalid(v, "unknown resource");
}

#[test]
fn duplicate_overtime_resource_is_rejected() {
    let mut v = example_value();
    let entry = v["overtime"]["resources"][0].clone();
    v["overtime"]["resources"] = serde_json::json!([entry, entry]);
    expect_invalid(v, "duplicate overtime resource");
}

#[test]
fn late_penalty_without_due_at_is_rejected() {
    let mut v = example_value();
    v["orders"][0].as_object_mut().unwrap().remove("due_at");
    expect_invalid(v, "without due_at");
}

#[test]
fn negative_late_penalty_is_rejected() {
    let mut v = example_value();
    v["orders"][0]["late_penalty_per_hour"] = serde_json::json!(-2.0);
    expect_invalid(v, "non-negative");
}

#[test]
fn non_finite_late_penalty_is_rejected() {
    let text = include_str!("../examples/overtime_plan.json").replace(
        "\"late_penalty_per_hour\": 40.0",
        "\"late_penalty_per_hour\": 1e999",
    );
    assert!(serde_json::from_str::<ScheduleInput>(&text).is_err());
    let mut input: ScheduleInput =
        serde_json::from_str(include_str!("../examples/overtime_plan.json")).unwrap();
    input.orders[0].late_penalty_per_hour = Some(f64::NAN);
    let err = resolve(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(err.message.contains("finite"), "{err}");
}

#[test]
fn malformed_due_at_is_rejected() {
    let mut v = example_value();
    v["orders"][0]["due_at"] = serde_json::json!("2026-01-06 12:20");
    expect_invalid(v, "invalid local datetime");
}

#[test]
fn nonexistent_due_at_in_spring_forward_gap_is_rejected() {
    let mut v = example_value();
    v["site"]["zone"] = serde_json::json!("Europe/Berlin");
    v["orders"][0]["due_at"] = serde_json::json!("2026-03-29T02:15:00");
    let err = resolve(&serde_json::from_value::<ScheduleInput>(v).unwrap()).unwrap_err();
    assert_eq!(err.code, ErrorCode::NonexistentLocalTime);
}

#[test]
fn conflicting_duplicate_order_due_dates_are_rejected() {
    let mut v = example_value();
    let mut second = v["orders"][0].clone();
    second["quantity"] = serde_json::json!(1);
    second["due_at"] = serde_json::json!("2026-01-06T13:00:00");
    v["orders"] = serde_json::json!([v["orders"][0].clone(), second]);
    expect_invalid(v, "conflicting due_at");
}

// --- CLI surface ---

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_bobbin-works")
}

#[test]
fn cli_overtime_json_reports_the_worked_example() {
    let out = std::process::Command::new(bin())
        .args([
            "overtime",
            "-i",
            "examples/overtime_plan.json",
            "-f",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["baseline"]["total_tardiness_seconds"], 10800);
    assert_eq!(v["extended"]["total_tardiness_seconds"], 3600);
    assert_eq!(v["overtime"][0]["extensions"][0]["minutes"], 120);
    assert_eq!(v["total_overtime_cost"], 30.0);
    assert_eq!(v["penalty_saved"], 80.0);
    assert_eq!(v["net_cost_delta"], -50.0);
    assert_eq!(v["verified_minimal"], true);
}

#[test]
fn cli_overtime_human_reports_the_trade_off() {
    let out = std::process::Command::new(bin())
        .args(["overtime", "-i", "examples/overtime_plan.json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8(out.stdout).unwrap();
    assert!(s.contains("Baseline (zero overtime)"), "{}", s);
    assert!(s.contains("tardiness 3h 00m 00s"), "{}", s);
    assert!(s.contains("tardiness 1h 00m 00s"), "{}", s);
    assert!(s.contains("Finish       2026-01-05  +120 min"), "{}", s);
    assert!(s.contains("Penalty saved: 80.00"), "{}", s);
    assert!(s.contains("Net cost delta: -50.00"), "{}", s);
    assert!(s.contains("Verified coordinate-wise minimal: yes"), "{}", s);
}

#[test]
fn cli_overtime_is_deterministic() {
    let run = || {
        std::process::Command::new(bin())
            .args([
                "overtime",
                "-i",
                "examples/overtime_plan.json",
                "-f",
                "json",
            ])
            .output()
            .unwrap()
    };
    let first = run();
    let second = run();
    assert!(first.status.success());
    assert_eq!(first.stdout, second.stdout);
}

#[test]
fn cli_overtime_failure_paths_exit_1_with_typed_errors() {
    let dir = std::env::temp_dir().join("bobbin-works-overtime-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let base = include_str!("../examples/overtime_plan.json");
    let cases: Vec<(&str, String, &str)> = vec![
        (
            "negative-cost",
            base.replace(
                "\"overtime_cost_per_hour\": 15.0",
                "\"overtime_cost_per_hour\": -3.0",
            ),
            "non-negative",
        ),
        (
            "negative-cap",
            base.replace(
                "\"max_overtime_minutes_per_day\": 120",
                "\"max_overtime_minutes_per_day\": -10",
            ),
            "non-negative",
        ),
        (
            "negative-penalty",
            base.replace(
                "\"late_penalty_per_hour\": 40.0",
                "\"late_penalty_per_hour\": -2.0",
            ),
            "non-negative",
        ),
    ];
    for (name, text, needle) in cases {
        let path = dir.join(format!("{name}.json"));
        std::fs::write(&path, text).unwrap();
        let out = std::process::Command::new(bin())
            .args(["overtime", "-i", path.to_str().unwrap()])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{name}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(err.contains("InvalidInput"), "{name}: {err}");
        assert!(err.contains(needle), "{name}: {err}");
    }
    // An f64-overflowing literal is a parse failure, still exit 1.
    for (name, from, to) in [
        (
            "non-finite-cost",
            "\"overtime_cost_per_hour\": 15.0",
            "\"overtime_cost_per_hour\": 1e999",
        ),
        (
            "non-finite-penalty",
            "\"late_penalty_per_hour\": 40.0",
            "\"late_penalty_per_hour\": 1e999",
        ),
    ] {
        let path = dir.join(format!("{name}.json"));
        std::fs::write(&path, base.replace(from, to)).unwrap();
        let out = std::process::Command::new(bin())
            .args(["overtime", "-i", path.to_str().unwrap()])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{name}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(err.contains("number out of range"), "{name}: {err}");
    }
}

#[test]
fn rejects_duplicate_orders_with_inconsistent_due_date_presence() {
    let mut base: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string("examples/overtime_plan.json").unwrap())
            .unwrap();
    // Dated followed by undated for the same product.
    base["orders"] = serde_json::json!([
        {
            "product": "A",
            "quantity": 1,
            "due_at": "2026-01-06T12:20:00",
            "late_penalty_per_hour": 40.0
        },
        {
            "product": "A",
            "quantity": 14
        }
    ]);
    let input: bobbin_works::model::ScheduleInput = serde_json::from_value(base.clone()).unwrap();
    let err = bobbin_works::model::resolve(&input).unwrap_err();
    assert_eq!(err.code, bobbin_works::error::ErrorCode::InvalidInput);

    // Undated followed by dated for the same product.
    base["orders"] = serde_json::json!([
        { "product": "A", "quantity": 14 },
        {
            "product": "A",
            "quantity": 1,
            "due_at": "2026-01-06T12:20:00",
            "late_penalty_per_hour": 40.0
        }
    ]);
    let input: bobbin_works::model::ScheduleInput = serde_json::from_value(base).unwrap();
    let err = bobbin_works::model::resolve(&input).unwrap_err();
    assert_eq!(err.code, bobbin_works::error::ErrorCode::InvalidInput);
}

#[test]
fn rejects_overflowing_monetary_rates_with_arithmetic_overflow() {
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string("examples/overtime_plan.json").unwrap())
            .unwrap();
    v["orders"][0]["late_penalty_per_hour"] = serde_json::json!(1e308);
    let input: bobbin_works::model::ScheduleInput = serde_json::from_value(v.clone()).unwrap();
    let resolved = bobbin_works::model::resolve(&input).unwrap();
    let err = bobbin_works::overtime::overtime_plan(&resolved).unwrap_err();
    assert_eq!(err.code, bobbin_works::error::ErrorCode::ArithmeticOverflow);

    // Normal penalty rate, overflowing overtime cost rate.
    v["orders"][0]["late_penalty_per_hour"] = serde_json::json!(40.0);
    v["overtime"]["resources"][0]["overtime_cost_per_hour"] = serde_json::json!(1e308);
    let input: bobbin_works::model::ScheduleInput = serde_json::from_value(v).unwrap();
    let resolved = bobbin_works::model::resolve(&input).unwrap();
    let err = bobbin_works::overtime::overtime_plan(&resolved).unwrap_err();
    assert_eq!(err.code, bobbin_works::error::ErrorCode::ArithmeticOverflow);
}

#[test]
fn balanced_two_station_line_grants_synchronized_overtime() {
    // Two balanced stations (Sew 60 min, Finish 60 min) sharing one shift,
    // qty 9, due Jan 5 18:00. Extending either station alone cannot reduce
    // tardiness; synchronized overtime on both stations rescues unit 9.
    let v = serde_json::json!({
        "site": { "name": "Balanced", "zone": "UTC" },
        "production_dates": ["2026-01-05", "2026-01-06"],
        "shifts": [
            { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Sew", "Finish"] }
        ],
        "resources": ["Sew", "Finish"],
        "products": [
            {
                "name": "A",
                "route": [
                    { "resource": "Sew", "minutes": 60 },
                    { "resource": "Finish", "minutes": 60 }
                ]
            }
        ],
        "orders": [
            {
                "product": "A",
                "quantity": 9,
                "due_at": "2026-01-05T18:00:00",
                "late_penalty_per_hour": 100.0
            }
        ],
        "sequence": ["A"],
        "overtime": {
            "resources": [
                { "resource": "Sew", "max_overtime_minutes_per_day": 120, "overtime_cost_per_hour": 10.0 },
                { "resource": "Finish", "max_overtime_minutes_per_day": 120, "overtime_cost_per_hour": 10.0 }
            ]
        }
    });
    let input: bobbin_works::model::ScheduleInput = serde_json::from_value(v).unwrap();
    let resolved = bobbin_works::model::resolve(&input).unwrap();
    let plan = bobbin_works::overtime::overtime_plan(&resolved).unwrap();
    assert_eq!(plan.baseline.total_tardiness_seconds, 57_600);
    assert!(
        plan.extended.total_tardiness_seconds < plan.baseline.total_tardiness_seconds,
        "expected synchronized overtime to reduce tardiness, got {} -> {}",
        plan.baseline.total_tardiness_seconds,
        plan.extended.total_tardiness_seconds
    );
    assert!(plan.total_overtime_minutes > 0);
    assert!(plan.net_cost_delta < 0.0);
    assert!(plan.verified_minimal);
}

#[test]
fn overtime_on_shared_shift_leaves_other_resources_nominal() {
    // Only Finish has overtime allowance on a shift shared with Sew.
    // Sew can still release at most 8 units on day 1 (480 / 60 = 8);
    // the 9th unit must stay on day 2 despite Finish working 120 min overtime.
    let v = serde_json::json!({
        "site": { "name": "Shared", "zone": "UTC" },
        "production_dates": ["2026-01-05", "2026-01-06"],
        "shifts": [
            { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Sew", "Finish"] }
        ],
        "resources": ["Sew", "Finish"],
        "products": [
            {
                "name": "A",
                "route": [
                    { "resource": "Sew", "minutes": 60 },
                    { "resource": "Finish", "minutes": 60 }
                ]
            }
        ],
        "orders": [
            {
                "product": "A",
                "quantity": 9,
                "due_at": "2026-01-05T17:00:00",
                "late_penalty_per_hour": 100.0
            }
        ],
        "sequence": ["A"],
        "overtime": {
            "resources": [
                { "resource": "Finish", "max_overtime_minutes_per_day": 120, "overtime_cost_per_hour": 10.0 }
            ]
        }
    });
    let input: bobbin_works::model::ScheduleInput = serde_json::from_value(v).unwrap();
    let resolved = bobbin_works::model::resolve(&input).unwrap();
    let plan = bobbin_works::overtime::overtime_plan(&resolved).unwrap();
    // Because Sew is NOT extended, unit 9 still finishes on Jan 6 at 10:00 (or 09:00),
    // never on Jan 5; Finish alone cannot pull Sew's 9th unit onto Jan 5.
    let finish_ot = plan
        .overtime
        .iter()
        .find(|r| r.resource == "Finish")
        .unwrap();
    let comp = plan.extended.orders[0].completion.unwrap();
    assert_eq!(
        comp.date_naive(),
        chrono::NaiveDate::from_ymd_opt(2026, 1, 6).unwrap(),
        "Finish overtime leaked onto Sew: completion={comp}, finish_ot={finish_ot:?}"
    );
    assert!(plan.verified_minimal);
}
