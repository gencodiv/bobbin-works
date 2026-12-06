//! Progressive transfer-bundle flow: hand-traced schedules, exact WIP and
//! lead-time reporting, conservation, and backward compatibility.

use bobbin_works::{resolve, schedule, ErrorCode, ScheduleInput};
use chrono::{DateTime, TimeZone, Utc};

fn utc(h: u32, m: u32) -> DateTime<Utc> {
    // Accepts minute values >= 60 (e.g. utc(8, 60) == 09:00).
    Utc.with_ymd_and_hms(2026, 1, 5, 0, 0, 0).unwrap()
        + chrono::Duration::minutes(i64::from(h) * 60 + i64::from(m))
}

fn resolve_value(v: serde_json::Value) -> bobbin_works::model::Resolved {
    resolve(&serde_json::from_value::<ScheduleInput>(v).unwrap()).unwrap()
}

/// UTC single day 08:00-16:00, Sew (drum) 10 min -> Finish 5 min, one style
/// "Tee"; the order's quantity and transfer batch vary per test.
fn tee_input(qty: u64, batch: Option<u32>) -> serde_json::Value {
    let mut order = serde_json::json!({ "product": "Tee", "quantity": qty });
    if let Some(b) = batch {
        order["transfer_batch_size"] = serde_json::json!(b);
    }
    serde_json::json!({
        "site": { "name": "Line", "zone": "UTC" },
        "production_dates": ["2026-01-05"],
        "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00",
                      "resources": ["Sew", "Finish"] } ],
        "resources": ["Sew", "Finish"],
        "products": [ { "name": "Tee", "route": [
            { "resource": "Sew", "minutes": 10 },
            { "resource": "Finish", "minutes": 5 } ] } ],
        "orders": [ order ],
        "sequence": ["Tee"]
    })
}

#[test]
fn hand_traced_two_unit_bundles() {
    // Drum sews unit k in [08:00 + 10(k-1), 08:00 + 10k). A bundle of 2
    // transfers when its second unit leaves the drum; Finish works 2 x 5 min.
    //   b1 (u1,u2): released 08:20 -> Finish 08:20-08:30
    //   b2 (u3,u4): released 08:40 -> Finish 08:40-08:50
    //   b3 (u5,u6): released 09:00 -> Finish 09:00-09:10
    let out = schedule(&resolve_value(tee_input(6, Some(2)))).unwrap();

    assert_eq!(out.drum.operations.len(), 6);
    for (i, op) in out.drum.operations.iter().enumerate() {
        assert_eq!(op.unit, i as u64 + 1);
        assert_eq!(op.units, 1);
        assert_eq!(op.start, utc(8, 10 * i as u32));
        assert_eq!(op.end, utc(8, 10 * (i as u32 + 1)));
    }

    let finish = out
        .downstream
        .iter()
        .find(|t| t.resource == "Finish")
        .unwrap();
    assert_eq!(finish.operations.len(), 3);
    let expected = [
        (1_u64, 2_u64, utc(8, 20), utc(8, 30)),
        (3, 2, utc(8, 40), utc(8, 50)),
        (5, 2, utc(9, 0), utc(9, 10)),
    ];
    for (op, (unit, units, start, end)) in finish.operations.iter().zip(expected) {
        assert_eq!(
            (op.unit, op.units, op.start, op.end),
            (unit, units, start, end)
        );
        assert!(!op.tail);
    }
    // Zero resource overlap: consecutive operations never overlap.
    for w in finish.operations.windows(2) {
        assert!(w[0].end <= w[1].start);
    }

    // WIP intervals [drum finish, final completion):
    //   u1 [08:10,08:30) u2 [08:20,08:30) u3 [08:30,08:50)
    //   u4 [08:40,08:50) u5 [08:50,09:10) u6 [09:00,09:10)
    // Peak 2; lead times 20/10/20/10/20/10 min = 5400 s total, 900 s average.
    let flow = out.flow.expect("batch order must produce a flow summary");
    assert_eq!(flow.products.len(), 1);
    let p = &flow.products[0];
    assert_eq!(p.product, "Tee");
    assert_eq!(p.transfer_batch_size, 2);
    assert_eq!(p.units, 6);
    assert_eq!(p.peak_wip_units, 2);
    assert_eq!(p.total_lead_time_seconds, 5400);
    assert_eq!(p.average_lead_time_seconds, 900.0);
    assert_eq!(flow.peak_wip_units, 2);
    assert_eq!(flow.average_lead_time_seconds, 900.0);
    assert_eq!(flow.makespan_seconds, 4200); // 08:00 -> 09:10

    // Conservation: every released unit appears exactly once downstream.
    let downstream_units: u64 = finish.operations.iter().map(|o| o.units).sum();
    assert_eq!(downstream_units, 6);
    assert_eq!(out.released[0].quantity, 6);
    assert!(out.deferred.is_empty());
}

#[test]
fn smaller_batches_reduce_makespan_vs_full_lot() {
    // Full lot (B = quantity): Finish waits for all 6 units, runs 09:00-09:30.
    let full = schedule(&resolve_value(tee_input(6, Some(6)))).unwrap();
    let finish = full
        .downstream
        .iter()
        .find(|t| t.resource == "Finish")
        .unwrap();
    assert_eq!(finish.operations.len(), 1);
    assert_eq!(finish.operations[0].units, 6);
    assert_eq!(finish.operations[0].start, utc(9, 0));
    assert_eq!(finish.operations[0].end, utc(9, 30));
    let full_flow = full.flow.unwrap();
    assert_eq!(full_flow.makespan_seconds, 5400); // 08:00 -> 09:30
    assert_eq!(full_flow.peak_wip_units, 6);
    // Lead times 80/70/60/50/40/30 min = 19800 s.
    assert_eq!(full_flow.products[0].total_lead_time_seconds, 19800);

    let batched = schedule(&resolve_value(tee_input(6, Some(2)))).unwrap();
    assert_eq!(batched.flow.unwrap().makespan_seconds, 4200);

    // Unit transfer (omitted batch): Finish u6 runs 09:00-09:05.
    let unit = schedule(&resolve_value(tee_input(6, None))).unwrap();
    assert!(unit.flow.is_none());
    let finish = unit
        .downstream
        .iter()
        .find(|t| t.resource == "Finish")
        .unwrap();
    let last_end = finish.operations.iter().map(|o| o.end).max().unwrap();
    assert_eq!(last_end, utc(9, 5));

    // 65 min (unit) < 70 min (B=2) < 90 min (full lot).
    assert!(last_end < utc(9, 10));
    assert!(utc(9, 10) < utc(9, 30));
}

#[test]
fn batch_one_operations_match_unit_transfer_and_legacy_json_is_unchanged() {
    let with_b1 = schedule(&resolve_value(tee_input(6, Some(1)))).unwrap();
    let without = schedule(&resolve_value(tee_input(6, None))).unwrap();
    // Identical operations; only the flow summary distinguishes B=1.
    assert_eq!(
        serde_json::to_value(&with_b1.drum).unwrap(),
        serde_json::to_value(&without.drum).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&with_b1.downstream).unwrap(),
        serde_json::to_value(&without.downstream).unwrap()
    );
    assert!(without.flow.is_none());
    let flow = with_b1.flow.unwrap();
    assert_eq!(flow.products[0].transfer_batch_size, 1);

    // Legacy Wave 1/2 inputs: no flow block, no units field anywhere.
    for example in ["berlin.json", "changeover.json", "learning_curve.json"] {
        let text = std::fs::read_to_string(format!("examples/{example}")).unwrap();
        let resolved = resolve(&serde_json::from_str::<ScheduleInput>(&text).unwrap()).unwrap();
        let out = schedule(&resolved).unwrap();
        let json = bobbin_works::report::json(&out);
        assert!(!json.contains("\"flow\""), "{example} gained a flow block");
        assert!(
            !json.contains("\"units\""),
            "{example} gained a units field"
        );
    }
}

#[test]
fn final_remainder_batch_is_shorter() {
    // qty 5, B 2: bundles 2/2/1. The last bundle is unit 5 alone.
    //   b1 08:20-08:30, b2 08:40-08:50, b3 (u5) 08:50-08:55.
    let out = schedule(&resolve_value(tee_input(5, Some(2)))).unwrap();
    let finish = out
        .downstream
        .iter()
        .find(|t| t.resource == "Finish")
        .unwrap();
    assert_eq!(finish.operations.len(), 3);
    assert_eq!(finish.operations[2].unit, 5);
    assert_eq!(finish.operations[2].units, 1);
    assert_eq!(finish.operations[2].start, utc(8, 50));
    assert_eq!(finish.operations[2].end, utc(8, 55));
    let flow = out.flow.unwrap();
    assert_eq!(flow.makespan_seconds, 3300); // 08:00 -> 08:55
    assert_eq!(flow.peak_wip_units, 2);
    // Lead times 20/10/20/10/5 min = 3900 s, average 780 s.
    assert_eq!(flow.products[0].total_lead_time_seconds, 3900);
    assert_eq!(flow.products[0].average_lead_time_seconds, 780.0);
    let units: u64 = finish.operations.iter().map(|o| o.units).sum();
    assert_eq!(units, 5);
}

#[test]
fn three_step_route_moves_bundles_station_to_station() {
    // Sew 10 -> Finish 5 -> Pack 2, qty 4, B 2.
    //   Finish: b1 08:20-08:30, b2 08:40-08:50
    //   Pack:   b1 08:30-08:34, b2 08:50-08:54
    let mut v = tee_input(4, Some(2));
    v["products"][0]["route"] = serde_json::json!([
        { "resource": "Sew", "minutes": 10 },
        { "resource": "Finish", "minutes": 5 },
        { "resource": "Pack", "minutes": 2 }
    ]);
    v["resources"] = serde_json::json!(["Sew", "Finish", "Pack"]);
    v["shifts"][0]["resources"] = serde_json::json!(["Sew", "Finish", "Pack"]);
    let out = schedule(&resolve_value(v)).unwrap();

    let pack = out
        .downstream
        .iter()
        .find(|t| t.resource == "Pack")
        .unwrap();
    assert_eq!(pack.operations.len(), 2);
    assert_eq!((pack.operations[0].unit, pack.operations[0].units), (1, 2));
    assert_eq!(pack.operations[0].start, utc(8, 30));
    assert_eq!(pack.operations[0].end, utc(8, 34));
    assert_eq!(pack.operations[1].start, utc(8, 50));
    assert_eq!(pack.operations[1].end, utc(8, 54));

    // WIP: u1 [08:10,08:34) u2 [08:20,08:34) u3 [08:30,08:54) u4 [08:40,08:54)
    // Peak 3 at [08:30,08:34); lead times 24/14/24/14 min = 4560 s, avg 1140 s.
    let flow = out.flow.unwrap();
    assert_eq!(flow.peak_wip_units, 3);
    assert_eq!(flow.products[0].total_lead_time_seconds, 4560);
    assert_eq!(flow.products[0].average_lead_time_seconds, 1140.0);
    assert_eq!(flow.makespan_seconds, 3240); // 08:00 -> 08:54
}

#[test]
fn zero_transfer_batch_is_rejected() {
    let err = resolve(&serde_json::from_value::<ScheduleInput>(tee_input(6, Some(0))).unwrap())
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(
        err.message.contains("transfer_batch_size"),
        "{}",
        err.message
    );
    assert!(err.message.contains("at least 1"), "{}", err.message);
}

#[test]
fn transfer_batch_over_quantity_is_rejected() {
    let err = resolve(&serde_json::from_value::<ScheduleInput>(tee_input(6, Some(7))).unwrap())
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(
        err.message.contains("greater than its quantity"),
        "{}",
        err.message
    );
}

#[test]
fn conflicting_duplicate_order_batches_are_rejected() {
    let mut v = tee_input(2, Some(2));
    v["orders"] = serde_json::json!([
        { "product": "Tee", "quantity": 2, "transfer_batch_size": 2 },
        { "product": "Tee", "quantity": 2 }
    ]);
    let err = resolve(&serde_json::from_value::<ScheduleInput>(v).unwrap()).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(
        err.message.contains("conflicting transfer_batch_size"),
        "{}",
        err.message
    );
}

#[test]
fn batches_consume_changeovers_between_styles() {
    // A and B both Sew 10 -> Finish 5, qty 2 each, B = 2; changeover A->B
    // 10 min on every switching resource.
    //   Sew:    A 08:00-08:20, setup 08:20-08:30, B 08:30-08:50
    //   Finish: A bundle 08:20-08:30; B bundle released 08:50, so setup
    //           08:50-09:00 then the bundle 09:00-09:10.
    let v = serde_json::json!({
        "site": { "name": "Line", "zone": "UTC" },
        "production_dates": ["2026-01-05"],
        "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00",
                      "resources": ["Sew", "Finish"] } ],
        "resources": ["Sew", "Finish"],
        "products": [
            { "name": "A", "route": [ { "resource": "Sew", "minutes": 10 },
                                       { "resource": "Finish", "minutes": 5 } ] },
            { "name": "B", "route": [ { "resource": "Sew", "minutes": 10 },
                                       { "resource": "Finish", "minutes": 5 } ] }
        ],
        "orders": [
            { "product": "A", "quantity": 2, "transfer_batch_size": 2 },
            { "product": "B", "quantity": 2, "transfer_batch_size": 2 }
        ],
        "sequence": ["A", "B"],
        "changeovers": { "entries": [
            { "from_product": "A", "to_product": "B", "setup_minutes": 10 } ] }
    });
    let out = schedule(&resolve_value(v)).unwrap();
    let finish = out
        .downstream
        .iter()
        .find(|t| t.resource == "Finish")
        .unwrap();
    assert_eq!(finish.setups.len(), 1);
    assert_eq!(finish.setups[0].start, utc(8, 50));
    assert_eq!(finish.setups[0].end, utc(9, 0));
    assert_eq!(finish.operations.len(), 2);
    assert_eq!(finish.operations[1].product, "B");
    assert_eq!(finish.operations[1].units, 2);
    assert_eq!(finish.operations[1].start, utc(9, 0));
    assert_eq!(finish.operations[1].end, utc(9, 10));
    let flow = out.flow.unwrap();
    assert_eq!(flow.makespan_seconds, 4200); // 08:00 -> 09:10
    assert_eq!(flow.peak_wip_units, 2);
    assert_eq!(flow.products.len(), 2);
}

#[test]
fn batches_apply_the_learning_curve_of_their_start_day() {
    // Tee Sew 10 -> Finish 10, curve [0.5], qty 2, B 2. Every ramped unit is
    // ceil(600 / 0.5) = 1200 s. Drum: u1 08:00-08:20, u2 08:20-08:40. The
    // bundle starts 08:40 and consumes 2 x 1200 = 2400 s: 08:40-09:20.
    let mut v = tee_input(2, Some(2));
    v["products"][0]["route"][1]["minutes"] = serde_json::json!(10);
    v["products"][0]["learning_curve"] = serde_json::json!({ "daily_efficiency": [0.5] });
    let out = schedule(&resolve_value(v)).unwrap();

    assert_eq!(out.drum.operations[0].end, utc(8, 20));
    assert_eq!(out.drum.operations[1].end, utc(8, 40));
    let finish = out
        .downstream
        .iter()
        .find(|t| t.resource == "Finish")
        .unwrap();
    assert_eq!(finish.operations.len(), 1);
    assert_eq!(finish.operations[0].units, 2);
    assert_eq!(finish.operations[0].start, utc(8, 40));
    assert_eq!(finish.operations[0].end, utc(9, 20));

    // Ramp: nominal 2 x (600 + 600) = 2400 s, effective 4800 s, loss 2400 s.
    assert_eq!(out.ramp.len(), 1);
    assert_eq!(out.ramp[0].nominal_run_seconds, 2400);
    assert_eq!(out.ramp[0].effective_run_seconds, 4800);
    assert_eq!(out.ramp[0].ramp_loss_seconds, 2400);

    // Lead times: u1 [08:20,09:20) = 3600 s, u2 [08:40,09:20) = 2400 s.
    let flow = out.flow.unwrap();
    assert_eq!(flow.products[0].total_lead_time_seconds, 6000);
    assert_eq!(flow.products[0].average_lead_time_seconds, 3000.0);
    assert_eq!(flow.peak_wip_units, 2);
    assert_eq!(flow.makespan_seconds, 4800); // 08:00 -> 09:20
}

#[test]
fn batch_pauses_across_downstream_downtime() {
    // Finish down 08:25-08:35. Bundle 1 (600 s) starts 08:20, works
    // 08:20-08:25, pauses, resumes 08:35-08:40. Bundle 2: 08:40-08:50.
    let mut v = tee_input(4, Some(2));
    v["reason_codes"] = serde_json::json!([ { "code": "PM-01", "category": "planned" } ]);
    v["downtime"] = serde_json::json!([
        { "resource": "Finish", "start": "2026-01-05T08:25:00",
          "end": "2026-01-05T08:35:00", "reason": "PM-01", "category": "planned" }
    ]);
    let out = schedule(&resolve_value(v)).unwrap();
    let finish = out
        .downstream
        .iter()
        .find(|t| t.resource == "Finish")
        .unwrap();
    assert_eq!(finish.operations.len(), 2);
    let b1 = &finish.operations[0];
    assert_eq!(b1.segments.len(), 2);
    assert_eq!(b1.segments[0].start, utc(8, 20));
    assert_eq!(b1.segments[0].end, utc(8, 25));
    assert_eq!(b1.segments[1].start, utc(8, 35));
    assert_eq!(b1.segments[1].end, utc(8, 40));
    assert_eq!(b1.end, utc(8, 40));
    assert_eq!(finish.operations[1].start, utc(8, 40));
    assert_eq!(finish.operations[1].end, utc(8, 50));
    for op in &finish.operations {
        for seg in &op.segments {
            assert!(seg.end <= utc(8, 25) || seg.start >= utc(8, 35));
        }
    }
    let units: u64 = finish.operations.iter().map(|o| o.units).sum();
    assert_eq!(units, 4);
}

#[test]
fn mixed_batch_and_unit_transfer_never_overlap() {
    // A transfers in bundles of 2 (qty 4); C transfers unit by unit (qty 2).
    // Finish: A b1 08:20-08:30, b2 08:40-08:50; C u1 08:50-08:55, u2 09:00-09:05.
    let v = serde_json::json!({
        "site": { "name": "Line", "zone": "UTC" },
        "production_dates": ["2026-01-05"],
        "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00",
                      "resources": ["Sew", "Finish"] } ],
        "resources": ["Sew", "Finish"],
        "products": [
            { "name": "A", "route": [ { "resource": "Sew", "minutes": 10 },
                                       { "resource": "Finish", "minutes": 5 } ] },
            { "name": "C", "route": [ { "resource": "Sew", "minutes": 10 },
                                       { "resource": "Finish", "minutes": 5 } ] }
        ],
        "orders": [
            { "product": "A", "quantity": 4, "transfer_batch_size": 2 },
            { "product": "C", "quantity": 2 }
        ],
        "sequence": ["A", "C"]
    });
    let out = schedule(&resolve_value(v)).unwrap();
    let finish = out
        .downstream
        .iter()
        .find(|t| t.resource == "Finish")
        .unwrap();
    assert_eq!(finish.operations.len(), 4);
    for w in finish.operations.windows(2) {
        assert!(
            w[0].end <= w[1].start,
            "operations overlap: {:?} {:?}",
            w[0],
            w[1]
        );
    }
    for op in &finish.operations {
        for seg in &op.segments {
            for other in &op.segments {
                if seg.start < other.start {
                    assert!(seg.end <= other.start);
                }
            }
        }
    }
    let a_units: u64 = finish
        .operations
        .iter()
        .filter(|o| o.product == "A")
        .map(|o| o.units)
        .sum();
    let c_units: u64 = finish
        .operations
        .iter()
        .filter(|o| o.product == "C")
        .map(|o| o.units)
        .sum();
    assert_eq!((a_units, c_units), (4, 2));
    let flow = out.flow.unwrap();
    assert_eq!(flow.products.len(), 2);
    assert_eq!(flow.products[0].transfer_batch_size, 2);
    assert_eq!(flow.products[1].transfer_batch_size, 1);
}

#[test]
fn deferred_units_never_enter_the_flow() {
    // Sew 60 min x 10 units = 600 > 480 available: 8 released, 2 deferred.
    // B = 4: two full bundles; the flow counts only the 8 released units.
    let mut v = tee_input(10, Some(4));
    v["products"][0]["route"][0]["minutes"] = serde_json::json!(60);
    let out = schedule(&resolve_value(v)).unwrap();
    assert_eq!(out.released[0].quantity, 8);
    assert_eq!(out.deferred[0].quantity, 2);
    let flow = out.flow.unwrap();
    assert_eq!(flow.products[0].units, 8);
    let finish = out
        .downstream
        .iter()
        .find(|t| t.resource == "Finish")
        .unwrap();
    let units: u64 = finish.operations.iter().map(|o| o.units).sum();
    assert_eq!(units, 8);
}

// --- CLI surface ---

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_bobbin-works")
}

#[test]
fn cli_reports_the_bundle_flow_example() {
    let out = std::process::Command::new(bin())
        .args([
            "schedule",
            "-i",
            "examples/transfer_batch.json",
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
    assert_eq!(v["flow"]["makespan_seconds"], 4200);
    assert_eq!(v["flow"]["peak_wip_units"], 2);
    assert_eq!(v["flow"]["products"][0]["average_lead_time_seconds"], 900.0);
    assert_eq!(v["downstream"][0]["operations"][0]["units"], 2);
}

#[test]
fn cli_human_report_shows_the_flow_section() {
    let out = std::process::Command::new(bin())
        .args(["schedule", "-i", "examples/transfer_batch.json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8(out.stdout).unwrap();
    assert!(s.contains("Progressive bundle flow"), "{}", s);
    assert!(s.contains("Peak WIP: 2 units"), "{}", s);
    assert!(s.contains("Makespan: 4200 s"), "{}", s);
}

#[test]
fn cli_schedule_is_deterministic_with_batches() {
    let run = || {
        std::process::Command::new(bin())
            .args([
                "schedule",
                "-i",
                "examples/transfer_batch.json",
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
fn cli_rejects_invalid_transfer_batch() {
    let dir = std::env::temp_dir().join("bobbin-works-batch-tests");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, batch) in [("zero", 0), ("over", 7)] {
        let v = tee_input(6, Some(batch));
        let path = dir.join(format!("batch-{name}.json"));
        std::fs::write(&path, serde_json::to_string(&v).unwrap()).unwrap();
        for cmd in ["validate", "schedule"] {
            let out = std::process::Command::new(bin())
                .args([cmd, "-i", path.to_str().unwrap()])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(1), "{cmd} batch={batch}");
            let err = String::from_utf8(out.stderr).unwrap();
            assert!(err.contains("InvalidInput"), "{cmd} batch={batch}: {err}");
            assert!(
                err.contains("transfer_batch_size"),
                "{cmd} batch={batch}: {err}"
            );
        }
    }
}

#[test]
fn single_step_route_with_bundles_has_zero_wip_and_lead_time() {
    let v = serde_json::json!({
        "site": { "name": "Line", "zone": "UTC" },
        "production_dates": ["2026-01-05"],
        "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00",
                      "resources": ["Sew"] } ],
        "resources": ["Sew"],
        "products": [
            { "name": "Tee", "route": [ { "resource": "Sew", "minutes": 10 } ] }
        ],
        "orders": [
            { "product": "Tee", "quantity": 6, "transfer_batch_size": 2 }
        ],
        "sequence": ["Tee"]
    });
    let out = schedule(&resolve_value(v)).unwrap();
    let flow = out.flow.expect("flow summary present");
    assert_eq!(flow.peak_wip_units, 0);
    assert_eq!(flow.average_lead_time_seconds, 0.0);
    assert_eq!(flow.makespan_seconds, 3600);
    assert_eq!(flow.products[0].peak_wip_units, 0);
    assert_eq!(flow.products[0].total_lead_time_seconds, 0);
}
