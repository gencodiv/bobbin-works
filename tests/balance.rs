//! Deterministic line balancing: the analytical six-operation garment DAG,
//! exact takt arithmetic, machine compatibility, and failure paths.

use bobbin_works::balance::{balance, BalanceInput, OperationInput};
use bobbin_works::ErrorCode;

fn op(id: &str, name: &str, smv: f64, machine: &str, preds: &[&str]) -> OperationInput {
    OperationInput {
        id: id.into(),
        name: name.into(),
        smv_minutes: smv,
        machine_type: machine.into(),
        predecessors: preds.iter().map(|s| (*s).to_owned()).collect(),
    }
}

/// The canonical garment fixture (examples/balance.json): Dress-101, 480-min
/// shift, 400 units/day target -> takt 1.2 min. Hand-derived RPW assignment:
///   PW: a 4.6, b 3.2, c 3.0, d 2.2, e 1.0, f 0.4 (minutes)
///   S1 overlock [a] 0.6, S2 single-needle [b] 1.0, S3 overlock [c] 0.8,
///   S4 overlock [d] 1.2, S5 single-needle [e] 0.6, S6 manual [f] 0.4.
fn garment() -> BalanceInput {
    serde_json::from_str(include_str!("../examples/balance.json")).unwrap()
}

#[test]
fn analytical_six_operation_garment_dag() {
    let out = balance(&garment()).unwrap();

    assert_eq!(out.takt_time_minutes, 1.2);
    assert_eq!(out.total_smv_minutes, 4.6);
    // ceil(4.6 / 1.2) = ceil(3.8333) = 4.
    assert_eq!(out.theoretical_min_stations, 4);
    assert_eq!(out.station_count, 6);

    let expect = [
        ("S1", "overlock", vec!["a"], 0.6, 0.6),
        ("S2", "single-needle", vec!["b"], 1.0, 0.2),
        ("S3", "overlock", vec!["c"], 0.8, 0.4),
        ("S4", "overlock", vec!["d"], 1.2, 0.0),
        ("S5", "single-needle", vec!["e"], 0.6, 0.6),
        ("S6", "manual", vec!["f"], 0.4, 0.8),
    ];
    assert_eq!(out.stations.len(), expect.len());
    for (st, (id, machine, ops, cycle, idle)) in out.stations.iter().zip(expect.iter()) {
        assert_eq!(st.id, *id);
        assert_eq!(st.machine_type, *machine);
        assert_eq!(st.operations, *ops);
        assert!((st.cycle_time_minutes - cycle).abs() < 1e-9, "{}", st.id);
        assert!((st.idle_time_minutes - idle).abs() < 1e-9, "{}", st.id);
    }

    assert_eq!(out.bottleneck_station, "S4");
    assert_eq!(out.bottleneck_cycle_time_minutes, 1.2);
    // efficiency = 4.6 / (6 * 1.2) = 4.6 / 7.2 = 0.638888...
    assert!((out.line_balance_efficiency - 4.6 / 7.2).abs() < 1e-12);
    assert!((out.balance_delay_percent - (1.0 - 4.6 / 7.2) * 100.0).abs() < 1e-9);
    // throughput = 480 / 1.2 = 400 units per shift.
    assert_eq!(out.theoretical_max_throughput_per_shift, 400.0);

    // Idle reconciles: sum(idle) = stations*bottleneck - total = 7.2 - 4.6.
    let idle_sum: f64 = out.stations.iter().map(|s| s.idle_time_minutes).sum();
    assert!((idle_sum - 2.6).abs() < 1e-9);
}

#[test]
fn precedence_never_moves_a_successor_to_an_earlier_station() {
    let out = balance(&garment()).unwrap();
    let station_of = |id: &str| -> usize {
        out.stations
            .iter()
            .position(|s| s.operations.iter().any(|o| o == id))
            .unwrap()
    };
    let input = garment();
    for op in &input.operations {
        for pred in &op.predecessors {
            assert!(
                station_of(pred) <= station_of(&op.id),
                "{} precedes {} but sits in a later station",
                pred,
                op.id
            );
        }
    }
}

#[test]
fn explicit_takt_matches_target_derived_takt() {
    let mut input = garment();
    input.target_daily_output = None;
    input.takt_time_minutes = Some(1.2);
    let out = balance(&input).unwrap();
    assert_eq!(out.takt_time_minutes, 1.2);
    assert_eq!(out.station_count, 6);
    assert_eq!(out.bottleneck_station, "S4");
    assert!(out.target_daily_output.is_none());
}

#[test]
fn station_count_limit_is_infeasible_when_too_small() {
    let mut input = garment();
    input.station_count = Some(3);
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InfeasibleBalance);
    assert!(err.message.contains("station_count 3"), "{}", err.message);
    // The message reports the full RPW heuristic station count (6, not 4),
    // not an early-exit count and not a proven mathematical lower bound.
    assert!(
        err.message
            .contains("RPW heuristic assignment needs 6 stations"),
        "{}",
        err.message
    );
}

#[test]
fn station_count_above_need_uses_only_what_rpw_requires() {
    let mut input = garment();
    input.station_count = Some(10);
    let out = balance(&input).unwrap();
    assert_eq!(out.station_count, 6);
}

#[test]
fn station_count_equal_to_need_succeeds() {
    let mut input = garment();
    input.station_count = Some(6);
    let out = balance(&input).unwrap();
    assert_eq!(out.station_count, 6);
}

#[test]
fn operation_smv_exceeding_takt_is_infeasible() {
    let input = BalanceInput {
        style: None,
        operations: vec![op("a", "Too long", 2.0, "m", &[])],
        available_shift_minutes: 480.0,
        target_daily_output: Some(400), // takt 1.2 < 2.0
        takt_time_minutes: None,
        station_count: None,
        operators: None,
    };
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InfeasibleBalance);
    assert!(err.message.contains("operation 'a'"), "{}", err.message);
    assert!(err.message.contains("takt"), "{}", err.message);
}

#[test]
fn cyclic_precedence_is_a_typed_error() {
    let input = BalanceInput {
        style: None,
        operations: vec![
            op("a", "A", 0.5, "m", &["b"]),
            op("b", "B", 0.5, "m", &["a"]),
        ],
        available_shift_minutes: 480.0,
        target_daily_output: Some(400),
        takt_time_minutes: None,
        station_count: None,
        operators: None,
    };
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::CyclicPrecedence);
    assert!(err.message.contains("cycle"), "{}", err.message);
}

#[test]
fn self_precedence_is_a_cycle() {
    let input = BalanceInput {
        style: None,
        operations: vec![op("a", "A", 0.5, "m", &["a"])],
        available_shift_minutes: 480.0,
        target_daily_output: Some(400),
        takt_time_minutes: None,
        station_count: None,
        operators: None,
    };
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::CyclicPrecedence);
}

#[test]
fn unknown_predecessor_rejected() {
    let input = BalanceInput {
        style: None,
        operations: vec![op("a", "A", 0.5, "m", &["ghost"])],
        available_shift_minutes: 480.0,
        target_daily_output: Some(400),
        takt_time_minutes: None,
        station_count: None,
        operators: None,
    };
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(
        err.message.contains("unknown predecessor 'ghost'"),
        "{}",
        err.message
    );
}

#[test]
fn single_operation_line_is_perfectly_balanced() {
    let input = BalanceInput {
        style: Some("Tee".into()),
        operations: vec![op("a", "Hem", 0.6, "overlock", &[])],
        available_shift_minutes: 480.0,
        target_daily_output: Some(400),
        takt_time_minutes: None,
        station_count: None,
        operators: None,
    };
    let out = balance(&input).unwrap();
    assert_eq!(out.station_count, 1);
    assert_eq!(out.theoretical_min_stations, 1);
    assert_eq!(out.bottleneck_station, "S1");
    assert_eq!(out.line_balance_efficiency, 1.0);
    assert_eq!(out.balance_delay_percent, 0.0);
    assert_eq!(out.stations[0].idle_time_minutes, 0.0);
    assert_eq!(out.theoretical_max_throughput_per_shift, 800.0);
}

#[test]
fn bottleneck_tie_breaks_on_lowest_station_number() {
    // Two independent operations on different machines, each exactly the takt.
    let input = BalanceInput {
        style: None,
        operations: vec![op("p", "P", 0.6, "m1", &[]), op("q", "Q", 0.6, "m2", &[])],
        available_shift_minutes: 480.0,
        target_daily_output: Some(800), // takt 0.6
        takt_time_minutes: None,
        station_count: None,
        operators: None,
    };
    let out = balance(&input).unwrap();
    assert_eq!(out.station_count, 2);
    assert_eq!(out.bottleneck_station, "S1");
    assert_eq!(out.line_balance_efficiency, 1.0);
}

#[test]
fn rank_tie_breaks_on_id_then_packs_deterministically() {
    // Two independent equal-SMV operations on one machine fit one station.
    let input = BalanceInput {
        style: None,
        operations: vec![op("y", "Y", 0.5, "m", &[]), op("x", "X", 0.5, "m", &[])],
        available_shift_minutes: 480.0,
        target_daily_output: Some(480), // takt 1.0
        takt_time_minutes: None,
        station_count: None,
        operators: None,
    };
    let out = balance(&input).unwrap();
    assert_eq!(out.station_count, 1);
    assert_eq!(out.stations[0].operations, vec!["x", "y"]);
}

#[test]
fn machine_type_splits_stations() {
    // Same machine packs; a different machine opens a new station even when
    // capacity remains.
    let input = BalanceInput {
        style: None,
        operations: vec![
            op("a", "A", 0.3, "overlock", &[]),
            op("b", "B", 0.3, "single-needle", &[]),
            op("c", "C", 0.3, "overlock", &[]),
        ],
        available_shift_minutes: 480.0,
        target_daily_output: Some(480), // takt 1.0
        takt_time_minutes: None,
        station_count: None,
        operators: None,
    };
    let out = balance(&input).unwrap();
    // PW equal (0.3 each), rank by id: a, b, c. a->S1 overlock; b->S2
    // single-needle; c fits S1 (0.3+0.3=0.6<=1.0) -> S1 [a,c].
    assert_eq!(out.station_count, 2);
    assert_eq!(out.stations[0].operations, vec!["a", "c"]);
    assert_eq!(out.stations[1].operations, vec!["b"]);
}

fn invalid_input(operations: Vec<OperationInput>) -> BalanceInput {
    BalanceInput {
        style: None,
        operations,
        available_shift_minutes: 480.0,
        target_daily_output: Some(400),
        takt_time_minutes: None,
        station_count: None,
        operators: None,
    }
}

#[test]
fn duplicate_operation_id_rejected() {
    let err = balance(&invalid_input(vec![
        op("a", "A", 0.5, "m", &[]),
        op("a", "A2", 0.5, "m", &[]),
    ]))
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(
        err.message.contains("duplicate operation id"),
        "{}",
        err.message
    );
}

#[test]
fn zero_or_negative_smv_rejected() {
    for smv in [0.0, -1.0] {
        let err = balance(&invalid_input(vec![op("a", "A", smv, "m", &[])])).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidInput);
    }
}

#[test]
fn non_finite_smv_rejected() {
    let err = balance(&invalid_input(vec![op("a", "A", f64::INFINITY, "m", &[])])).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(err.message.contains("finite"), "{}", err.message);
}

#[test]
fn empty_operations_rejected() {
    let err = balance(&invalid_input(vec![])).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
}

#[test]
fn both_target_and_takt_rejected() {
    let mut input = garment();
    input.takt_time_minutes = Some(1.2);
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(err.message.contains("not both"), "{}", err.message);
}

#[test]
fn neither_target_nor_takt_rejected() {
    let mut input = garment();
    input.target_daily_output = None;
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
}

#[test]
fn zero_target_rejected() {
    let mut input = garment();
    input.target_daily_output = Some(0);
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
}

#[test]
fn zero_station_count_rejected() {
    let mut input = garment();
    input.station_count = Some(0);
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
}

#[test]
fn repeating_takt_is_exact_not_float_rounded() {
    // 480 min / 7 units = 68.571428... min takt. An operation of 68 min fits;
    // the theoretical minimum for a 480-min total is ceil(480 / (480/7)) = 7.
    let input = BalanceInput {
        style: None,
        operations: vec![op("a", "A", 68.0, "m", &[])],
        available_shift_minutes: 480.0,
        target_daily_output: Some(7),
        takt_time_minutes: None,
        station_count: None,
        operators: None,
    };
    let out = balance(&input).unwrap();
    assert_eq!(out.station_count, 1);
    assert!((out.takt_time_minutes - 480.0 / 7.0).abs() < 1e-9);
}

#[test]
fn balance_is_deterministic_across_invocations() {
    let first = bobbin_works::report::balance_json(&balance(&garment()).unwrap());
    let second = bobbin_works::report::balance_json(&balance(&garment()).unwrap());
    assert_eq!(first, second);
}
