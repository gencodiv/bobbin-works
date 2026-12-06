//! Style learning-curve ramp-up: hand-traced multi-day acceptance, exact
//! integer ceiling, day attribution and reset, downstream ramp, deferral, and
//! boundary validation. Exercised through the public `resolve` / `schedule`
//! surface and the JSON report.

use bobbin_works::model::LearningCurveInput;
use bobbin_works::{resolve, schedule, ErrorCode, ScheduleInput};
use chrono::{TimeZone, Utc};

fn resolve_json(json: &str) -> Result<bobbin_works::model::Resolved, bobbin_works::BobbinError> {
    let input: ScheduleInput = serde_json::from_str(json).unwrap();
    resolve(&input)
}

fn at(day: u32, h: u32, m: u32, s: u32) -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, day, h, m, s).unwrap()
}

fn segment_seconds(segments: &[bobbin_works::interval::Interval]) -> i64 {
    segments
        .iter()
        .map(|i| (i.end - i.start).num_seconds())
        .sum()
}

fn ramp_of<'a>(
    out: &'a bobbin_works::ScheduleOutput,
    product: &str,
) -> &'a bobbin_works::ProductRamp {
    out.ramp.iter().find(|r| r.product == product).unwrap()
}

/// The canonical ramp fixture (examples/learning_curve.json). Hand-derived:
///   Tee  base 480 s, profile [0.6, 0.8, 1.0] -> day seconds 800 / 600 / 480.
///     Jan 5: 28800/800 = 36 units; Jan 6: 28800/600 = 48; Jan 7: 6 (2880 s).
///   Polo base 480 s, profile [0.5, 1.0] -> day seconds 960 / 480, reset on the
///     Tee->Polo changeover. Jan 7: 26 units after the 960 s setup; Jan 8: 4.
#[test]
fn hand_traced_multi_day_ramp_and_reset() {
    let resolved = resolve_json(include_str!("../examples/learning_curve.json")).unwrap();
    let out = schedule(&resolved).unwrap();

    // Nothing deferred; the ramp fits inside the four-day horizon.
    assert!(out.deferred.is_empty());
    assert_eq!(out.released.len(), 2);
    assert_eq!(out.released[0].quantity, 90); // Tee
    assert_eq!(out.released[1].quantity, 30); // Polo

    let ops = &out.drum.operations;
    assert_eq!(ops.len(), 120);

    // Tee day 1: 36 units of 800 s, 08:00 -> 16:00 on Jan 5.
    assert_eq!(ops[0].start, at(5, 8, 0, 0));
    assert_eq!(ops[0].end, at(5, 8, 13, 20)); // 800 s
    assert_eq!(segment_seconds(&ops[0].segments), 800);
    assert_eq!(ops[35].end, at(5, 16, 0, 0));
    // Tee day 2: 48 units of 600 s, 08:00 -> 16:00 on Jan 6.
    assert_eq!(ops[36].start, at(6, 8, 0, 0));
    assert_eq!(ops[36].end, at(6, 8, 10, 0)); // 600 s
    assert_eq!(ops[83].end, at(6, 16, 0, 0));
    // Tee day 3: 6 units of 480 s, 08:00 -> 08:48 on Jan 7.
    assert_eq!(ops[84].start, at(7, 8, 0, 0));
    assert_eq!(ops[89].end, at(7, 8, 48, 0));

    // Changeover Tee->Polo: 16 min = 960 s, 08:48 -> 09:04 on Jan 7.
    assert_eq!(out.drum.setups.len(), 1);
    let setup = &out.drum.setups[0];
    assert_eq!(setup.start, at(7, 8, 48, 0));
    assert_eq!(setup.end, at(7, 9, 4, 0));
    assert_eq!(segment_seconds(&setup.segments), 960);

    // Polo resets to day 1 (0.5 -> 960 s), NOT Tee's day 4. 26 units Jan 7.
    assert_eq!(ops[90].product, "Polo");
    assert_eq!(ops[90].start, at(7, 9, 4, 0));
    assert_eq!(ops[90].end, at(7, 9, 20, 0)); // 960 s proves the reset
    assert_eq!(segment_seconds(&ops[90].segments), 960);
    assert_eq!(ops[115].end, at(7, 16, 0, 0));
    // Polo day 2 (1.0 -> 480 s): 4 units Jan 8, 08:00 -> 08:32.
    assert_eq!(ops[116].start, at(8, 8, 0, 0));
    assert_eq!(segment_seconds(&ops[116].segments), 480);
    assert_eq!(ops[119].end, at(8, 8, 32, 0));

    // Ramp loss per style, hand-summed:
    //   Tee  nominal 90*480 = 43200; effective 36*800 + 48*600 + 6*480 = 60480.
    //   Polo nominal 30*480 = 14400; effective 26*960 + 4*480 = 26880.
    let tee = ramp_of(&out, "Tee");
    assert_eq!(tee.nominal_run_seconds, 43200);
    assert_eq!(tee.effective_run_seconds, 60480);
    assert_eq!(tee.ramp_loss_seconds, 17280);
    let polo = ramp_of(&out, "Polo");
    assert_eq!(polo.nominal_run_seconds, 14400);
    assert_eq!(polo.effective_run_seconds, 26880);
    assert_eq!(polo.ramp_loss_seconds, 12480);

    // The JSON report carries the ramp block.
    let v: serde_json::Value = serde_json::from_str(&bobbin_works::report::json(&out)).unwrap();
    assert_eq!(v["ramp"][0]["product"], "Tee");
    assert_eq!(v["ramp"][0]["ramp_loss_seconds"], 17280);
    assert_eq!(v["ramp"][1]["ramp_loss_seconds"], 12480);
}

/// A single-entry profile persists for every later day (day 5+ semantics).
#[test]
fn last_profile_entry_persists_for_later_days() {
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05", "2026-01-06", "2026-01-07"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Line"] } ],
      "resources": ["Line"],
      "products": [ { "name": "A", "route": [ { "resource": "Line", "minutes": 8 } ],
        "learning_curve": { "daily_efficiency": [0.6] } } ],
      "orders": [ { "product": "A", "quantity": 80 } ],
      "sequence": ["A"]
    }"#;
    let out = schedule(&resolve_json(json).unwrap()).unwrap();
    // Every day uses 0.6 -> 800 s. 36 + 36 + 8 = 80 units.
    assert_eq!(out.drum.operations.len(), 80);
    assert_eq!(segment_seconds(&out.drum.operations[0].segments), 800);
    assert_eq!(segment_seconds(&out.drum.operations[72].segments), 800); // day 3
    assert_eq!(out.drum.operations[79].end, at(7, 9, 46, 40)); // 8 * 800 s = 6400 s
    let a = ramp_of(&out, "A");
    assert_eq!(a.nominal_run_seconds, 80 * 480);
    assert_eq!(a.effective_run_seconds, 80 * 800);
    assert_eq!(a.ramp_loss_seconds, 80 * 320);
}

/// Exact integer ceiling: ceil(600 / 0.85) = ceil(705.88..) = 706 s, not 705.
#[test]
fn effective_unit_time_is_exact_integer_ceiling() {
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Line"] } ],
      "resources": ["Line"],
      "products": [ { "name": "A", "route": [ { "resource": "Line", "minutes": 10 } ],
        "learning_curve": { "daily_efficiency": [0.85] } } ],
      "orders": [ { "product": "A", "quantity": 1 } ],
      "sequence": ["A"]
    }"#;
    let out = schedule(&resolve_json(json).unwrap()).unwrap();
    let op = &out.drum.operations[0];
    assert_eq!(op.start, at(5, 8, 0, 0));
    assert_eq!(op.end, at(5, 8, 11, 46)); // 706 s
    assert_eq!(segment_seconds(&op.segments), 706);
    assert_eq!(ramp_of(&out, "A").ramp_loss_seconds, 106);
}

/// A unit that pauses overnight keeps the ramp day of the shift it STARTED in;
/// the next unit advances the day. Day 1 eff 1000 s does not divide 28800 s, so
/// unit 29 spans Jan 5 -> Jan 6 at the day-1 rate, and unit 30 uses day 2 (800 s).
#[test]
fn ramp_day_follows_the_unit_start_production_date() {
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05", "2026-01-06"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Line"] } ],
      "resources": ["Line"],
      "products": [ { "name": "A", "route": [ { "resource": "Line", "minutes": 10 } ],
        "learning_curve": { "daily_efficiency": [0.6, 0.75] } } ],
      "orders": [ { "product": "A", "quantity": 40 } ],
      "sequence": ["A"]
    }"#;
    let out = schedule(&resolve_json(json).unwrap()).unwrap();
    let ops = &out.drum.operations;
    // Unit 29 starts Jan 5 15:46:40 (28 * 1000 s after 08:00), spans the night.
    let u29 = &ops[28];
    assert_eq!(u29.start, at(5, 15, 46, 40));
    assert_eq!(u29.segments.len(), 2);
    assert_eq!(u29.segments[0].end, at(5, 16, 0, 0));
    assert_eq!(u29.segments[1].start, at(6, 8, 0, 0));
    assert_eq!(u29.segments[1].end, at(6, 8, 3, 20));
    assert_eq!(segment_seconds(&u29.segments), 1000); // day-1 rate
                                                      // Unit 30 starts Jan 6 08:03:20 at the day-2 rate (800 s).
    let u30 = &ops[29];
    assert_eq!(u30.start, at(6, 8, 3, 20));
    assert_eq!(segment_seconds(&u30.segments), 800);
}

/// The curve applies to every resource on the route, each with its own day
/// counter; the ramp report aggregates nominal vs effective across all steps.
#[test]
fn downstream_resource_ramps_independently() {
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Mill", "Drill"] } ],
      "resources": ["Mill", "Drill"],
      "products": [ { "name": "A", "route": [
        { "resource": "Mill", "minutes": 10 }, { "resource": "Drill", "minutes": 10 } ],
        "learning_curve": { "daily_efficiency": [0.5] } } ],
      "orders": [ { "product": "A", "quantity": 1 } ],
      "sequence": ["A"]
    }"#;
    let out = schedule(&resolve_json(json).unwrap()).unwrap();
    // Mill 08:00 -> 08:20 (1200 s); Drill follows 08:20 -> 08:40 (1200 s).
    assert_eq!(out.drum.operations[0].end, at(5, 8, 20, 0));
    let drill = out
        .downstream
        .iter()
        .find(|t| t.resource == "Drill")
        .unwrap();
    assert_eq!(drill.operations[0].start, at(5, 8, 20, 0));
    assert_eq!(drill.operations[0].end, at(5, 8, 40, 0));
    assert_eq!(segment_seconds(&drill.operations[0].segments), 1200);
    // Two steps: nominal 2*600 = 1200, effective 2*1200 = 2400, loss 1200.
    let a = ramp_of(&out, "A");
    assert_eq!(a.nominal_run_seconds, 1200);
    assert_eq!(a.effective_run_seconds, 2400);
    assert_eq!(a.ramp_loss_seconds, 1200);
}

/// When the ramp overruns the horizon the unit defers whole, exactly like a
/// nominal overrun; only scheduled units contribute to the ramp report.
#[test]
fn ramp_overrun_defers_unit_whole() {
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "09:00", "resources": ["Line"] } ],
      "resources": ["Line"],
      "products": [ { "name": "A", "route": [ { "resource": "Line", "minutes": 10 } ],
        "learning_curve": { "daily_efficiency": [0.5] } } ],
      "orders": [ { "product": "A", "quantity": 4 } ],
      "sequence": ["A"]
    }"#;
    let out = schedule(&resolve_json(json).unwrap()).unwrap();
    // 3600 s available, 1200 s/unit -> 3 fit, the 4th defers.
    assert_eq!(out.drum.operations.len(), 3);
    assert_eq!(out.released[0].quantity, 3);
    assert_eq!(out.deferred.len(), 1);
    assert_eq!(out.deferred[0].quantity, 1);
    let a = ramp_of(&out, "A");
    assert_eq!(a.nominal_run_seconds, 3 * 600);
    assert_eq!(a.effective_run_seconds, 3 * 1200);
    assert_eq!(a.ramp_loss_seconds, 3 * 600);
}

/// An all-100% curve consumes exactly the nominal time (identical instants) and
/// reports zero ramp loss; the ramp block is present because a curve is declared.
#[test]
fn unity_curve_matches_nominal_instants_with_zero_loss() {
    let base = include_str!("../examples/berlin.json");
    let mut v: serde_json::Value = serde_json::from_str(base).unwrap();
    for p in v["products"].as_array_mut().unwrap() {
        p["learning_curve"] = serde_json::json!({ "daily_efficiency": [1.0] });
    }
    let base_out = schedule(&resolve_json(base).unwrap()).unwrap();
    let mut unity_out = schedule(&resolve_json(&v.to_string()).unwrap()).unwrap();
    for r in &unity_out.ramp {
        assert_eq!(r.ramp_loss_seconds, 0, "{}", r.product);
        assert_eq!(r.nominal_run_seconds, r.effective_run_seconds);
    }
    // With the (zero-loss) ramp block removed, the schedule is byte-identical
    // to the nominal one: a 100% curve consumes exactly the nominal instants.
    unity_out.ramp.clear();
    assert_eq!(
        bobbin_works::report::json(&base_out),
        bobbin_works::report::json(&unity_out)
    );
}

/// Omitting the curve leaves the schedule byte-identical: no ramp block leaks
/// into an unchanged schedule.
#[test]
fn absent_curve_keeps_berlin_byte_identical() {
    let base = include_str!("../examples/berlin.json");
    let out = schedule(&resolve_json(base).unwrap()).unwrap();
    assert!(out.ramp.is_empty());
    let json = bobbin_works::report::json(&out);
    assert!(!json.contains("\"ramp\""), "ramp block must be omitted");
    assert!(!json.contains("ramp_loss_seconds"));
}

fn curve_base() -> serde_json::Value {
    serde_json::json!({
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Line"] } ],
      "resources": ["Line"],
      "products": [ { "name": "A", "route": [ { "resource": "Line", "minutes": 10 } ],
        "learning_curve": { "daily_efficiency": [0.6] } } ],
      "orders": [ { "product": "A", "quantity": 1 } ],
      "sequence": ["A"]
    })
}

#[test]
fn invalid_efficiencies_are_rejected_loudly() {
    for bad in [0.0, -0.5, 1.5, 2.0] {
        let mut v = curve_base();
        v["products"][0]["learning_curve"]["daily_efficiency"] = serde_json::json!([bad]);
        let err = resolve_json(&v.to_string()).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidInput, "efficiency {bad}");
        assert!(err.message.contains("(0, 1]"), "{}", err.message);
    }
}

#[test]
fn empty_profile_is_rejected() {
    let mut v = curve_base();
    v["products"][0]["learning_curve"]["daily_efficiency"] = serde_json::json!([]);
    let err = resolve_json(&v.to_string()).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(err.message.contains("must not be empty"), "{}", err.message);
}

#[test]
fn efficiency_rounding_to_zero_is_rejected() {
    let mut v = curve_base();
    v["products"][0]["learning_curve"]["daily_efficiency"] = serde_json::json!([1e-9]);
    let err = resolve_json(&v.to_string()).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(err.message.contains("zero efficiency"), "{}", err.message);
}

#[test]
fn non_finite_efficiency_is_rejected() {
    let mut input: ScheduleInput = serde_json::from_value(curve_base()).unwrap();
    input.products[0].learning_curve = Some(LearningCurveInput {
        daily_efficiency: vec![f64::NAN],
    });
    let err = resolve(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(err.message.contains("finite"), "{}", err.message);
}

#[test]
fn ramp_is_deterministic_across_invocations() {
    let json = include_str!("../examples/learning_curve.json");
    let first = bobbin_works::report::json(&schedule(&resolve_json(json).unwrap()).unwrap());
    let second = bobbin_works::report::json(&schedule(&resolve_json(json).unwrap()).unwrap());
    assert_eq!(first, second);
}

#[test]
fn downstream_tail_pushed_past_midnight_uses_next_day_efficiency() {
    // Mill (drum) finishes unit 1 at 22:00 and unit 2 at 23:00 on 2026-01-05.
    // Drill (downstream) has shift 22:00-02:00 crossing midnight, with downtime
    // 23:00-02:00 covering the rest of the shift. Unit 1 runs 22:00-23:00 on
    // Drill (day 1, eff 0.5 -> 60 min = 3600 s). Unit 2 is ready at 23:00, has
    // no remaining available interval, and its tail starts at shift_end 02:00
    // on 2026-01-06 -> day 2 efficiency 1.0 -> 30 min (1800 s), ending 02:30.
    let json = serde_json::json!({
        "site": { "name": "Midnight", "zone": "UTC" },
        "production_dates": ["2026-01-05"],
        "shifts": [
            { "name": "M", "start": "19:00", "end": "23:00", "resources": ["Mill"] },
            { "name": "D", "start": "20:55", "end": "02:00", "resources": ["Drill"] }
        ],
        "resources": ["Mill", "Drill"],
        "reason_codes": [{ "code": "PM", "category": "planned" }],
        "downtime": [
            { "resource": "Drill", "start": "2026-01-05T23:00:00", "end": "2026-01-06T02:00:00", "reason": "PM", "category": "planned" }
        ],
        "products": [{
            "name": "A",
            "route": [
                { "resource": "Mill", "minutes": 60 },
                { "resource": "Drill", "minutes": 30 }
            ],
            "learning_curve": { "daily_efficiency": [0.5, 1.0] }
        }],
        "orders": [{ "product": "A", "quantity": 2 }],
        "sequence": ["A"],
        "recurring": false
    });
    let resolved = resolve_json(&json.to_string()).unwrap();
    let out = schedule(&resolved).unwrap();
    let drill = out
        .downstream
        .iter()
        .find(|t| t.resource == "Drill")
        .unwrap();
    assert_eq!(drill.operations.len(), 2);
    let u2 = &drill.operations[1];
    assert!(u2.tail);
    assert_eq!(u2.start.to_rfc3339(), "2026-01-06T02:00:00+00:00");
    assert_eq!(u2.end.to_rfc3339(), "2026-01-06T02:30:00+00:00");
}
