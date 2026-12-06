//! Operator skill-matrix assignment: hand-traced acceptance, minimax
//! optimality, deterministic id tie-breaks, effective metrics, infeasibility,
//! and boundary validation. Exercised through the public `balance` surface.

use std::collections::BTreeMap;

use bobbin_works::balance::{balance, BalanceInput, OperationInput, OperatorInput};
use bobbin_works::ErrorCode;

fn op(id: &str, smv: f64, machine: &str, preds: &[&str]) -> OperationInput {
    OperationInput {
        id: id.into(),
        name: id.into(),
        smv_minutes: smv,
        machine_type: machine.into(),
        predecessors: preds.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn operator(id: &str, skills: &[(&str, f64)]) -> OperatorInput {
    OperatorInput {
        id: id.into(),
        skills: skills
            .iter()
            .map(|(m, e)| ((*m).to_owned(), *e))
            .collect::<BTreeMap<String, f64>>(),
    }
}

fn skilled_example() -> BalanceInput {
    serde_json::from_str(include_str!("../examples/balance_skilled.json")).unwrap()
}

/// The canonical skilled fixture (examples/balance_skilled.json). Hand-derived
/// from the nominal RPW stations S1 overlock 0.6, S2 single-needle 1.0,
/// S3 overlock 0.8, S4 overlock 1.2, S5 single-needle 0.6, S6 manual 0.4:
///   overlock: S4(1.2)->anna(1.25)=0.96, S3(0.8)->ben(1.0)=0.8, S1(0.6)->cara(0.8)=0.75
///   single-needle: S2(1.0)->dan(1.5)=0.667, S5(0.6)->eve(1.0)=0.6
///   manual: S6(0.4)->fay(1.0)=0.4
/// Effective bottleneck S4 = 1.2/1.25 = 0.96 min (the lower bound, since anna is
/// the fastest overlock operator). Throughput 480/0.96 = 500; efficiency
/// sum(effective)/(6*0.96) = 4.17667/5.76 = 0.7251.
#[test]
fn hand_traced_skill_matrix_assignment() {
    let out = balance(&skilled_example()).unwrap();

    // Nominal balance is unchanged by the operator assignment.
    assert_eq!(out.station_count, 6);
    assert_eq!(out.bottleneck_station, "S4");
    assert_eq!(out.bottleneck_cycle_time_minutes, 1.2);
    assert_eq!(out.theoretical_max_throughput_per_shift, 400.0);
    assert!((out.line_balance_efficiency - 4.6 / 7.2).abs() < 1e-12);

    let expect = [
        ("S1", "cara", 0.8, 0.75),
        ("S2", "dan", 1.5, 1.0 / 1.5),
        ("S3", "ben", 1.0, 0.8),
        ("S4", "anna", 1.25, 0.96),
        ("S5", "eve", 1.0, 0.6),
        ("S6", "fay", 1.0, 0.4),
    ];
    for (st, (id, who, eff, cycle)) in out.stations.iter().zip(expect.iter()) {
        assert_eq!(st.id, *id);
        assert_eq!(st.assigned_operator.as_deref(), Some(*who), "{}", st.id);
        assert!(
            (st.operator_efficiency.unwrap() - eff).abs() < 1e-9,
            "{}",
            st.id
        );
        assert!(
            (st.effective_cycle_minutes.unwrap() - cycle).abs() < 1e-9,
            "{}: {} vs {}",
            st.id,
            st.effective_cycle_minutes.unwrap(),
            cycle
        );
    }

    assert_eq!(out.effective_bottleneck_station.as_deref(), Some("S4"));
    assert!((out.effective_bottleneck_cycle_time_minutes.unwrap() - 0.96).abs() < 1e-9);
    assert!((out.effective_throughput_per_shift.unwrap() - 500.0).abs() < 1e-9);
    // sum(effective) = 0.75 + 0.6667 + 0.8 + 0.96 + 0.6 + 0.4 = 4.17667.
    let sum_eff = 0.75 + 1.0 / 1.5 + 0.8 + 0.96 + 0.6 + 0.4;
    assert!((out.effective_balance_efficiency.unwrap() - sum_eff / (6.0 * 0.96)).abs() < 1e-9);
}

/// Equal-effective operators tie-break on the lower id.
#[test]
fn tie_breaks_on_lowest_operator_id() {
    let input = BalanceInput {
        style: None,
        operations: vec![op("a", 0.6, "m", &[])],
        available_shift_minutes: 480.0,
        target_daily_output: Some(400),
        takt_time_minutes: None,
        station_count: None,
        operators: Some(vec![
            operator("zara", &[("m", 1.0)]),
            operator("amy", &[("m", 1.0)]),
        ]),
    };
    let out = balance(&input).unwrap();
    assert_eq!(out.stations[0].assigned_operator.as_deref(), Some("amy"));
}

/// Minimax optimality: the fastest operator goes to the largest station so the
/// bottleneck effective cycle hits its lower bound (1.2 / 2.0 = 0.6), not the
/// 1.2 a naive station-order greedy would leave.
#[test]
fn assignment_minimizes_the_bottleneck_effective_cycle() {
    let input = BalanceInput {
        style: None,
        operations: vec![op("a", 1.2, "m", &[]), op("b", 0.6, "m", &[])],
        available_shift_minutes: 480.0,
        target_daily_output: Some(400), // takt 1.2
        takt_time_minutes: None,
        station_count: None,
        operators: Some(vec![
            operator("fast", &[("m", 2.0)]),
            operator("slow", &[("m", 1.0)]),
        ]),
    };
    let out = balance(&input).unwrap();
    assert_eq!(out.station_count, 2);
    // S1 (1.2) -> fast (0.6), S2 (0.6) -> slow (0.6); bottleneck 0.6.
    assert_eq!(out.stations[0].assigned_operator.as_deref(), Some("fast"));
    assert_eq!(out.stations[1].assigned_operator.as_deref(), Some("slow"));
    assert!((out.effective_bottleneck_cycle_time_minutes.unwrap() - 0.6).abs() < 1e-9);
    assert!((out.effective_throughput_per_shift.unwrap() - 800.0).abs() < 1e-9);
}

/// A slower-than-standard operator (multiplier < 1) lengthens the effective
/// cycle and lowers throughput below the nominal figure.
#[test]
fn slow_operator_reduces_effective_throughput() {
    let input = BalanceInput {
        style: None,
        operations: vec![op("a", 0.6, "m", &[])],
        available_shift_minutes: 480.0,
        target_daily_output: Some(400),
        takt_time_minutes: None,
        station_count: None,
        operators: Some(vec![operator("trainee", &[("m", 0.5)])]),
    };
    let out = balance(&input).unwrap();
    assert!((out.stations[0].effective_cycle_minutes.unwrap() - 1.2).abs() < 1e-9);
    assert_eq!(out.theoretical_max_throughput_per_shift, 800.0);
    assert!((out.effective_throughput_per_shift.unwrap() - 400.0).abs() < 1e-9);
}

/// A cross-skilled operator is assigned where it helps the bottleneck most.
#[test]
fn cross_skilled_operator_covers_multiple_machine_types() {
    let input = BalanceInput {
        style: None,
        operations: vec![op("a", 0.6, "m1", &[]), op("b", 0.6, "m2", &[])],
        available_shift_minutes: 480.0,
        target_daily_output: Some(800), // takt 0.6
        takt_time_minutes: None,
        station_count: None,
        operators: Some(vec![
            operator("multi", &[("m1", 1.0), ("m2", 1.0)]),
            operator("only1", &[("m1", 1.0)]),
        ]),
    };
    let out = balance(&input).unwrap();
    assert_eq!(out.station_count, 2);
    // only1 must take m1 (S1); multi takes m2 (S2). Both effective 0.6.
    assert_eq!(out.stations[0].assigned_operator.as_deref(), Some("only1"));
    assert_eq!(out.stations[1].assigned_operator.as_deref(), Some("multi"));
    assert!((out.effective_balance_efficiency.unwrap() - 1.0).abs() < 1e-9);
}

#[test]
fn missing_qualified_machine_type_is_infeasible() {
    let mut input = skilled_example();
    // Keep six operators but strip the only manual skill: S6 (manual) cannot be
    // staffed even though the headcount is sufficient.
    input.operators = Some(
        input
            .operators
            .unwrap()
            .into_iter()
            .map(|o| {
                if o.id == "fay" {
                    operator("fay", &[("overlock", 1.0)])
                } else {
                    o
                }
            })
            .collect(),
    );
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InfeasibleBalance);
    assert!(
        err.message.contains("machine_type 'manual'"),
        "{}",
        err.message
    );
}

#[test]
fn too_few_operators_is_infeasible() {
    let mut input = skilled_example();
    input.operators = Some(input.operators.unwrap().into_iter().take(5).collect());
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InfeasibleBalance);
    assert!(
        err.message.contains("not enough operators"),
        "{}",
        err.message
    );
}

#[test]
fn empty_operator_list_is_infeasible() {
    let mut input = skilled_example();
    input.operators = Some(vec![]);
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InfeasibleBalance);
}

/// Absent operators leave the balance byte-identical: no effective fields leak.
#[test]
fn absent_operators_keep_balance_byte_identical() {
    let base = include_str!("../examples/balance.json");
    let input: BalanceInput = serde_json::from_str(base).unwrap();
    let out = balance(&input).unwrap();
    let json = bobbin_works::report::balance_json(&out);
    assert!(!json.contains("assigned_operator"));
    assert!(!json.contains("effective_cycle_minutes"));
    assert!(!json.contains("effective_throughput_per_shift"));
    assert!(out.stations.iter().all(|s| s.assigned_operator.is_none()));
    assert!(out.effective_bottleneck_station.is_none());
}

#[test]
fn duplicate_operator_id_rejected() {
    let mut input = skilled_example();
    input.operators = Some(vec![
        operator("amy", &[("overlock", 1.0)]),
        operator("amy", &[("overlock", 1.0)]),
    ]);
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(
        err.message.contains("duplicate operator id"),
        "{}",
        err.message
    );
}

#[test]
fn empty_operator_id_rejected() {
    let mut input = skilled_example();
    input.operators = Some(vec![operator("", &[("overlock", 1.0)])]);
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(
        err.message.contains("operator id must not be empty"),
        "{}",
        err.message
    );
}

#[test]
fn non_positive_or_non_finite_multiplier_rejected() {
    for bad in [0.0, -1.0, f64::INFINITY, f64::NAN] {
        let mut input = skilled_example();
        input.operators = Some(vec![operator("amy", &[("overlock", bad)])]);
        let err = balance(&input).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidInput, "multiplier {bad}");
    }
}

#[test]
fn empty_skill_machine_type_rejected() {
    let mut input = skilled_example();
    input.operators = Some(vec![operator("amy", &[("", 1.0)])]);
    let err = balance(&input).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    assert!(
        err.message.contains("empty skill machine_type"),
        "{}",
        err.message
    );
}

#[test]
fn skill_matrix_is_deterministic_across_invocations() {
    let first = bobbin_works::report::balance_json(&balance(&skilled_example()).unwrap());
    let second = bobbin_works::report::balance_json(&balance(&skilled_example()).unwrap());
    assert_eq!(first, second);
}
