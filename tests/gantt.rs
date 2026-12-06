//! Deterministic SVG Gantt export: lane coverage, shift/downtime/setup/run
//! elements, spillover distinction, local-time labels, XML escaping,
//! determinism, and the CLI `--svg` file write.

use bobbin_works::{resolve, schedule, ScheduleInput};

fn berlin() -> (bobbin_works::ScheduleOutput, bobbin_works::model::Resolved) {
    let input: ScheduleInput =
        serde_json::from_str(include_str!("../examples/berlin.json")).unwrap();
    let resolved = resolve(&input).unwrap();
    let out = schedule(&resolved).unwrap();
    (out, resolved)
}

#[test]
fn svg_is_a_self_contained_document_with_every_lane() {
    let (out, resolved) = berlin();
    let svg = bobbin_works::gantt::svg(&out, &resolved.downtime);
    assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
    assert!(svg.trim_end().ends_with("</svg>"));
    // No external references: self-contained.
    assert!(!svg.contains("http://www.w3.org/1999/xlink"));
    assert!(!svg.contains("<image"));
    assert!(!svg.contains("href="));
    // Every resource lane is labelled.
    for r in ["Mill", "Drill", "Assemble"] {
        assert!(svg.contains(&format!(">{}</text>", r)), "missing lane {r}");
    }
    // The drum (Mill) is the first lane.
    let mill = svg.find(">Mill</text>").unwrap();
    let drill = svg.find(">Drill</text>").unwrap();
    let assemble = svg.find(">Assemble</text>").unwrap();
    assert!(mill < drill && mill < assemble);
}

#[test]
fn svg_draws_shift_downtime_setup_and_run_elements() {
    let (out, resolved) = berlin();
    let svg = bobbin_works::gantt::svg(&out, &resolved.downtime);
    // Shift window fill, downtime fill, and the product palette are present.
    assert!(svg.contains("#eef2f7"), "shift fill");
    assert!(svg.contains("#ef4444"), "downtime fill");
    assert!(svg.contains("#2563eb"), "product A color");
    // Berlin has a downstream tail: the spillover dash pattern must appear.
    assert!(
        svg.contains("stroke-dasharray=\"3,2\""),
        "spillover distinction"
    );
    // Local-time axis labels for the 08:00-16:00 Berlin shift.
    assert!(svg.contains(">08:00</text>"));
    assert!(svg.contains(">16:00</text>"));
    assert!(svg.contains("local time (Europe/Berlin)"));
}

#[test]
fn learning_curve_svg_shows_setup_and_multi_day_labels() {
    let input: ScheduleInput =
        serde_json::from_str(include_str!("../examples/learning_curve.json")).unwrap();
    let resolved = resolve(&input).unwrap();
    let out = schedule(&resolved).unwrap();
    let svg = bobbin_works::gantt::svg(&out, &resolved.downtime);
    assert!(svg.contains("#f59e0b"), "setup fill");
    assert!(svg.contains(">Tee</text>"), "Tee legend");
    assert!(svg.contains(">Polo</text>"), "Polo legend");
    // Multi-day axis carries the date.
    assert!(svg.contains("01-05 08:00"));
    assert!(svg.contains("01-08 16:00"));
}

#[test]
fn svg_is_deterministic() {
    let (out, resolved) = berlin();
    let first = bobbin_works::gantt::svg(&out, &resolved.downtime);
    let second = bobbin_works::gantt::svg(&out, &resolved.downtime);
    assert_eq!(first, second);
}

#[test]
fn svg_escapes_xml_special_characters() {
    let json = r#"{
      "site": { "name": "X", "zone": "UTC" },
      "production_dates": ["2026-01-05"],
      "shifts": [ { "name": "DAY", "start": "08:00", "end": "16:00", "resources": ["Line"] } ],
      "resources": ["Line"],
      "products": [ { "name": "A&B", "route": [ { "resource": "Line", "minutes": 5 } ] } ],
      "orders": [ { "product": "A&B", "quantity": 1 } ]
    }"#;
    let input: ScheduleInput = serde_json::from_str(json).unwrap();
    let resolved = resolve(&input).unwrap();
    let out = schedule(&resolved).unwrap();
    let svg = bobbin_works::gantt::svg(&out, &resolved.downtime);
    assert!(svg.contains("A&amp;B"), "ampersand must be escaped");
    assert!(!svg.contains("A&B</text>"), "raw ampersand must not appear");
}

#[test]
fn cli_svg_flag_writes_the_chart_file() {
    let dir = std::env::temp_dir().join("bobbin-works-gantt-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("berlin.svg");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_bobbin-works"))
        .args([
            "schedule",
            "-i",
            "examples/berlin.json",
            "--svg",
            path.to_str().unwrap(),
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
    let written = std::fs::read_to_string(&path).unwrap();
    let (output, resolved) = berlin();
    assert_eq!(
        written,
        bobbin_works::gantt::svg(&output, &resolved.downtime)
    );
    assert!(written.starts_with("<svg"));
    // The JSON report still goes to stdout alongside the file write.
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["bottleneck"], "Mill");
}

#[test]
fn cli_without_svg_flag_writes_no_file() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_bobbin-works"))
        .args(["schedule", "-i", "examples/berlin.json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8(out.stdout).unwrap();
    assert!(s.contains("Bottleneck: Mill"));
}

#[test]
fn svg_sanitizes_xml_1_0_forbidden_control_characters() {
    let json = serde_json::json!({
        "site": { "name": "Plant\u{0001}A", "zone": "UTC" },
        "production_dates": ["2026-01-05"],
        "shifts": [{ "name": "DAY", "start": "08:00", "end": "10:00", "resources": ["Line\u{0001}"] }],
        "resources": ["Line\u{0001}"],
        "products": [{ "name": "P\u{0001}\u{000B}2", "route": [{ "resource": "Line\u{0001}", "minutes": 30 }] }],
        "orders": [{ "product": "P\u{0001}\u{000B}2", "quantity": 1 }],
        "sequence": ["P\u{0001}\u{000B}2"]
    });
    let input: bobbin_works::ScheduleInput = serde_json::from_value(json).unwrap();
    let resolved = bobbin_works::resolve(&input).unwrap();
    let output = bobbin_works::schedule(&resolved).unwrap();
    let svg = bobbin_works::gantt::svg(&output, &resolved.downtime);
    assert!(svg.starts_with("<svg"));
    assert!(
        !svg.chars().any(|c| matches!(
            c,
            '\u{0000}'..='\u{0008}'
                | '\u{000B}'
                | '\u{000C}'
                | '\u{000E}'..='\u{001F}'
                | '\u{FFFE}'
                | '\u{FFFF}'
        )),
        "SVG must contain zero XML 1.0 forbidden characters"
    );
    assert!(svg.contains("Line\u{FFFD}"));
    assert!(svg.contains("P\u{FFFD}\u{FFFD}2"));
}
