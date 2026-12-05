//! The canonical Berlin fixture (ADR-001 section 10) must reproduce every number.

use bobbin_works::{resolve, schedule, ScheduleInput};
use chrono::{DateTime, LocalResult, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;

fn berlin() -> Tz {
    "Europe/Berlin".parse().unwrap()
}

/// Local wall clock on 2026-01-05 (Europe/Berlin, UTC+1) to a UTC instant.
fn local(h: u32, m: u32) -> DateTime<Utc> {
    let naive = NaiveDate::from_ymd_opt(2026, 1, 5)
        .unwrap()
        .and_hms_opt(h, m, 0)
        .unwrap();
    match berlin().from_local_datetime(&naive) {
        LocalResult::Single(dt) => dt.with_timezone(&Utc),
        other => panic!("expected single local time, got {:?}", other),
    }
}

fn run() -> bobbin_works::ScheduleOutput {
    let input: ScheduleInput =
        serde_json::from_str(include_str!("../examples/berlin.json")).unwrap();
    let resolved = resolve(&input).unwrap();
    schedule(&resolved).unwrap()
}

fn cap<'a>(
    out: &'a bobbin_works::ScheduleOutput,
    r: &str,
) -> &'a bobbin_works::capacity::ResourceCapacity {
    out.capacity.iter().find(|c| c.resource == r).unwrap()
}

#[test]
fn available_time_matches() {
    let out = run();
    assert_eq!(cap(&out, "Mill").available_minutes, 450);
    assert_eq!(cap(&out, "Drill").available_minutes, 480);
    assert_eq!(cap(&out, "Assemble").available_minutes, 480);
}

#[test]
fn load_matches() {
    let out = run();
    assert_eq!(cap(&out, "Mill").demand_minutes, 500);
    assert_eq!(cap(&out, "Drill").demand_minutes, 195);
    assert_eq!(cap(&out, "Assemble").demand_minutes, 85);
}

#[test]
fn utilization_matches() {
    let out = run();
    let mill = cap(&out, "Mill");
    assert!(
        (mill.demand_utilization.unwrap() - 500.0 / 450.0).abs() < 1e-9,
        "{}",
        mill.demand_utilization.unwrap()
    );
    assert!(
        (mill.actual_utilization.unwrap() - 1.0).abs() < 1e-9,
        "{}",
        mill.actual_utilization.unwrap()
    );
    let drill = cap(&out, "Drill");
    assert!((drill.demand_utilization.unwrap() - 195.0 / 480.0).abs() < 1e-9);
    let assemble = cap(&out, "Assemble");
    assert!((assemble.demand_utilization.unwrap() - 85.0 / 480.0).abs() < 1e-9);
}

#[test]
fn bottleneck_is_mill_with_50_minute_shortfall() {
    let out = run();
    assert_eq!(out.bottleneck.as_deref(), Some("Mill"));
    assert_eq!(out.shortfall_minutes, 50);
}

#[test]
fn drum_schedule_matches_exactly() {
    let out = run();
    assert_eq!(out.drum.resource, "Mill");
    let ops = &out.drum.operations;

    // Group by product, preserving drum order (A, B, C).
    let a: Vec<_> = ops.iter().filter(|o| o.product == "A").collect();
    let b: Vec<_> = ops.iter().filter(|o| o.product == "B").collect();
    let c: Vec<_> = ops.iter().filter(|o| o.product == "C").collect();

    assert_eq!(a.len(), 40);
    assert_eq!(b.len(), 25);
    assert_eq!(c.len(), 5);

    // A: 08:00 -> 11:50, with a 09:00-09:30 pause (downtime).
    assert_eq!(a[0].start, local(8, 0));
    assert_eq!(a[a.len() - 1].end, local(11, 50));
    // A is split across downtime: unit 12 ends 09:00, unit 13 starts 09:30.
    assert_eq!(a[11].end, local(9, 0));
    assert_eq!(a[12].start, local(9, 30));

    // B: 11:50 -> 15:10, continuous.
    assert_eq!(b[0].start, local(11, 50));
    assert_eq!(b[b.len() - 1].end, local(15, 10));

    // C: 5 units, 15:10 -> 16:00.
    assert_eq!(c[0].start, local(15, 10));
    assert_eq!(c[c.len() - 1].end, local(16, 0));
}

#[test]
fn rope_releases_40_a_25_b_5_c() {
    let out = run();
    let released: std::collections::BTreeMap<&str, u64> = out
        .released
        .iter()
        .map(|r| (r.product.as_str(), r.quantity))
        .collect();
    assert_eq!(released.get("A"), Some(&40));
    assert_eq!(released.get("B"), Some(&25));
    assert_eq!(released.get("C"), Some(&5));
}

#[test]
fn five_c_units_deferred_to_next_date() {
    let out = run();
    assert_eq!(out.deferred.len(), 1);
    let d = &out.deferred[0];
    assert_eq!(d.product, "C");
    assert_eq!(d.quantity, 5);
    assert_eq!(d.minutes, 50);
    assert_eq!(d.next_production_date, NaiveDate::from_ymd_opt(2026, 1, 6));
}

#[test]
fn downstream_fits_and_neither_constrains() {
    let out = run();
    let drill = cap(&out, "Drill");
    let assemble = cap(&out, "Assemble");
    // Demand-based fit (ADR step 7): 195 < 480 and 85 < 480.
    assert!(drill.demand_minutes <= drill.available_minutes);
    assert!(assemble.demand_minutes <= assemble.available_minutes);
    // Released units only, so scheduled < demand.
    assert_eq!(drill.scheduled_minutes, 175);
    assert_eq!(assemble.scheduled_minutes, 75);
}

#[test]
fn drum_stays_loaded_for_full_available_time() {
    let out = run();
    assert_eq!(cap(&out, "Mill").scheduled_minutes, 450);
}
