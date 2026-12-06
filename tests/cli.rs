//! End-to-end CLI tests through the built binary.

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_bobbin-works")
}

#[test]
fn schedule_human_reports_berlin() {
    let out = Command::new(bin())
        .args(["schedule", "-i", "examples/berlin.json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = String::from_utf8(out.stdout).unwrap();
    assert!(s.contains("Bottleneck: Mill"), "{}", s);
    assert!(s.contains("Shortfall: 50 min"), "{}", s);
    assert!(s.contains("A x 40  08:00 -> 11:50"), "{}", s);
    assert!(s.contains("B x 25  11:50 -> 15:10"), "{}", s);
    assert!(s.contains("C x  5  15:10 -> 16:00"), "{}", s);
    assert!(s.contains("C    5 units  50 min  -> 2026-01-06"), "{}", s);
}

#[test]
fn schedule_json_reports_machine_readable() {
    let out = Command::new(bin())
        .args(["schedule", "-i", "examples/berlin.json", "-f", "json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["bottleneck"], "Mill");
    assert_eq!(v["shortfall_minutes"], 50);
    assert_eq!(v["deferred"][0]["product"], "C");
    assert_eq!(v["deferred"][0]["quantity"], 5);
    // Capacity table is present and correct.
    let mill = v["capacity"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["resource"] == "Mill")
        .unwrap();
    assert_eq!(mill["available_minutes"], 450);
    assert_eq!(mill["demand_minutes"], 500);
}

#[test]
fn capacity_reports_bottleneck() {
    let out = Command::new(bin())
        .args(["capacity", "-i", "examples/berlin.json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8(out.stdout).unwrap();
    assert!(s.contains("Mill"), "{}", s);
    assert!(s.contains("bottleneck"), "{}", s);
}

#[test]
fn validate_accepts_berlin() {
    let out = Command::new(bin())
        .args(["validate", "-i", "examples/berlin.json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "valid");
}

#[test]
fn materialize_reports_dst_elapsed_time() {
    let out = Command::new(bin())
        .args([
            "materialize",
            "--zone",
            "Europe/Berlin",
            "--date",
            "2026-03-28",
            "--start",
            "22:00",
            "--end",
            "06:00",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8(out.stdout).unwrap();
    assert!(s.contains("nominal minutes: 480"), "{}", s);
    assert!(s.contains("actual minutes:  420"), "{}", s);
    assert!(s.contains("crosses DST:     true"), "{}", s);
}

#[test]
fn separate_invocations_produce_the_same_schedule() {
    let run = || {
        Command::new(bin())
            .args(["schedule", "-i", "examples/berlin.json", "-f", "json"])
            .output()
            .unwrap()
    };
    let first = run();
    let second = run();
    assert!(first.status.success());
    assert!(second.status.success());
    assert_eq!(first.stdout, second.stdout);
}

#[test]
fn validate_rejects_overlapping_downtime() {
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
    let dir = std::env::temp_dir().join("bobbin-works-cli-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("overlap.json");
    std::fs::write(&path, json).unwrap();
    let out = Command::new(bin())
        .args(["validate", "-i", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("OverlappingDowntime"), "{}", err);
}

fn overflow_fixture_json(drill_minutes: &str) -> String {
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
fn overflow_fixtures_exit_1_with_arithmetic_overflow() {
    // Huge downstream steps must produce a controlled ArithmeticOverflow error
    // (exit 1), never a panic (exit 101), in both debug and release builds.
    let dir = std::env::temp_dir().join("bobbin-works-cli-tests");
    std::fs::create_dir_all(&dir).unwrap();
    for drill_minutes in ["1000000000000", "1000000000000000", "1000000000000000000"] {
        let path = dir.join(format!("overflow-{drill_minutes}.json"));
        std::fs::write(&path, overflow_fixture_json(drill_minutes)).unwrap();
        for cmd in ["validate", "schedule"] {
            let out = Command::new(bin())
                .args([cmd, "-i", path.to_str().unwrap()])
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert_eq!(
                out.status.code(),
                Some(1),
                "{cmd} drill={drill_minutes}: expected exit 1, stderr: {stderr}"
            );
            assert!(
                stderr.contains("ArithmeticOverflow"),
                "{cmd} drill={drill_minutes}: {stderr}"
            );
        }
    }
}

#[test]
fn schedule_with_changeover_reports_setup_separately() {
    let out = Command::new(bin())
        .args(["schedule", "-i", "examples/changeover.json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = String::from_utf8(out.stdout).unwrap();
    assert!(s.contains("Setup (changeover demand)"), "{}", s);
    assert!(s.contains("Changeovers (setup)"), "{}", s);
    assert!(s.contains("A -> B   120 min  08:30 -> 12:00"), "{}", s);
    assert!(s.contains("(pause 09:00-09:30, 10:00-11:00)"), "{}", s);
    assert!(s.contains("Bottleneck: Mill"), "{}", s);
    assert!(s.contains("Shortfall: 0 min"), "{}", s);
}

#[test]
fn schedule_with_changeover_json_carries_setup_fields() {
    let out = Command::new(bin())
        .args(["schedule", "-i", "examples/changeover.json", "-f", "json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let mill = v["capacity"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["resource"] == "Mill")
        .unwrap();
    assert_eq!(mill["demand_minutes"], 90);
    assert_eq!(mill["setup_demand_minutes"], 120);
    assert_eq!(mill["scheduled_minutes"], 90);
    assert_eq!(mill["scheduled_setup_minutes"], 120);
    assert_eq!(v["drum"]["setups"][0]["setup_minutes"], 120);
    assert_eq!(v["shortfall_minutes"], 0);
}

#[test]
fn balance_human_reports_garment_example() {
    let out = Command::new(bin())
        .args(["balance", "-i", "examples/balance.json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = String::from_utf8(out.stdout).unwrap();
    assert!(s.contains("Style: Dress-101"), "{}", s);
    assert!(s.contains("Takt time: 1.200 min"), "{}", s);
    assert!(s.contains("Theoretical minimum stations: 4"), "{}", s);
    assert!(s.contains("Stations used: 6"), "{}", s);
    assert!(
        s.contains("Bottleneck station: S4 (cycle 1.200 min)"),
        "{}",
        s
    );
    assert!(s.contains("Line balance efficiency: 63.9%"), "{}", s);
    assert!(s.contains("Balance delay: 36.1%"), "{}", s);
    assert!(
        s.contains("Theoretical max throughput: 400.0 units per 480 min shift"),
        "{}",
        s
    );
}

#[test]
fn balance_json_reports_machine_readable() {
    let out = Command::new(bin())
        .args(["balance", "-i", "examples/balance.json", "-f", "json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["takt_time_minutes"], 1.2);
    assert_eq!(v["total_smv_minutes"], 4.6);
    assert_eq!(v["theoretical_min_stations"], 4);
    assert_eq!(v["station_count"], 6);
    assert_eq!(v["bottleneck_station"], "S4");
    assert_eq!(v["stations"][3]["operations"][0], "d");
    assert_eq!(v["theoretical_max_throughput_per_shift"], 400.0);
}

#[test]
fn balance_is_deterministic_across_invocations() {
    let run = || {
        Command::new(bin())
            .args(["balance", "-i", "examples/balance.json", "-f", "json"])
            .output()
            .unwrap()
    };
    let first = run();
    let second = run();
    assert!(first.status.success());
    assert_eq!(first.stdout, second.stdout);
}

#[test]
fn balance_rejects_cyclic_dag_with_typed_error() {
    let json = r#"{
      "operations": [
        { "id": "a", "name": "A", "smv_minutes": 0.5, "machine_type": "m", "predecessors": ["b"] },
        { "id": "b", "name": "B", "smv_minutes": 0.5, "machine_type": "m", "predecessors": ["a"] }
      ],
      "available_shift_minutes": 480,
      "target_daily_output": 400
    }"#;
    let dir = std::env::temp_dir().join("bobbin-works-cli-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("balance-cycle.json");
    std::fs::write(&path, json).unwrap();
    let out = Command::new(bin())
        .args(["balance", "-i", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("CyclicPrecedence"), "{}", err);
}

#[test]
fn balance_rejects_smv_over_takt_with_infeasible() {
    let json = r#"{
      "operations": [
        { "id": "a", "name": "A", "smv_minutes": 2.0, "machine_type": "m", "predecessors": [] }
      ],
      "available_shift_minutes": 480,
      "target_daily_output": 400
    }"#;
    let dir = std::env::temp_dir().join("bobbin-works-cli-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("balance-infeasible.json");
    std::fs::write(&path, json).unwrap();
    let out = Command::new(bin())
        .args(["balance", "-i", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("InfeasibleBalance"), "{}", err);
}

#[test]
fn validate_rejects_negative_changeover() {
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
      "changeovers": { "entries": [ { "from_product": "A", "to_product": "B", "setup_minutes": -5 } ] }
    }"#;
    let dir = std::env::temp_dir().join("bobbin-works-cli-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("changeover-negative.json");
    std::fs::write(&path, json).unwrap();
    let out = Command::new(bin())
        .args(["validate", "-i", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("InvalidInput"), "{}", err);
    assert!(err.contains("non-negative"), "{}", err);
}
