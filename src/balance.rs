//! Deterministic sewing-line / multi-station balancing (SALBP-1 heuristic).
//!
//! Given a style's operation breakdown with standard minute values (SMV),
//! precedence, and machine types, plus a takt time derived from target daily
//! output and available shift minutes (or given explicitly), assign operations
//! to stations with the Ranked Positional Weight heuristic (Helgeson & Birnie,
//! 1961). The assignment is deterministic: operations rank by positional
//! weight, then SMV, then id, and each takes the first station that respects
//! precedence, machine compatibility, and the takt capacity.
//!
//! All arithmetic is exact. SMV and shift lengths quantize to whole seconds at
//! the boundary; the takt is kept as an exact rational (numerator/denominator
//! seconds) and every capacity comparison uses integer cross-multiplication,
//! never floating-point rounding.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::{BobbinError, ErrorCode};
use crate::model::EFFICIENCY_SCALE;

/// One operation in a style's breakdown.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationInput {
    pub id: String,
    pub name: String,
    /// Standard minute value: the operation's work content in minutes.
    /// Fractional minutes are quantized to whole seconds at the boundary.
    pub smv_minutes: f64,
    pub machine_type: String,
    /// Operation ids that must complete before this one starts.
    #[serde(default)]
    pub predecessors: Vec<String>,
}

/// One operator and the machine types they are skilled on. Each skill maps a
/// `machine_type` to an efficiency multiplier: the operator's effective cycle
/// on a station of that machine is `station_cycle / multiplier`. A multiplier
/// above 1 is faster than the standard, below 1 slower; it must be positive.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperatorInput {
    pub id: String,
    /// machine_type -> efficiency multiplier. An operator with no skills is
    /// qualified for nothing and is never assigned.
    #[serde(default)]
    pub skills: BTreeMap<String, f64>,
}

/// The line-balancing input, in JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BalanceInput {
    /// Optional style name for the report.
    #[serde(default)]
    pub style: Option<String>,
    pub operations: Vec<OperationInput>,
    /// Available production time per shift, in minutes.
    pub available_shift_minutes: f64,
    /// Target units per day. Exactly one of `target_daily_output` and
    /// `takt_time_minutes` must be given. With `available_shift_minutes` this
    /// models a single shift per day: the target is demanded within that one
    /// shift. For multiple shifts, pass the total daily available minutes or
    /// an explicit takt.
    #[serde(default)]
    pub target_daily_output: Option<u64>,
    /// Explicit takt time in minutes, overriding the target-derived takt.
    #[serde(default)]
    pub takt_time_minutes: Option<f64>,
    /// Optional upper bound on the number of stations. When the assignment
    /// needs more, the balance is rejected as infeasible.
    #[serde(default)]
    pub station_count: Option<u64>,
    /// Optional operator skill matrix. When present, one qualified operator is
    /// assigned to every balanced station so the bottleneck effective cycle
    /// time is minimized; ties break deterministically by operator id. Absent,
    /// the balance is reported exactly as before.
    #[serde(default)]
    pub operators: Option<Vec<OperatorInput>>,
}

/// A validated operation with exact integer seconds.
#[derive(Debug, Clone)]
struct Operation {
    id: String,
    smv_seconds: i64,
    machine_type: String,
    predecessors: Vec<String>,
}

/// Exact takt as a rational number of seconds: `numerator / denominator`.
/// A target-derived takt keeps `available_seconds / target` unrounded; an
/// explicit takt is quantized to whole seconds (`denominator = 1`).
#[derive(Debug, Clone, Copy)]
struct Takt {
    numerator: i128,
    denominator: i128,
}

impl Takt {
    /// Whether `seconds` of work fit within one takt (exact cross-multiply).
    fn fits(&self, seconds: i128) -> bool {
        seconds * self.denominator <= self.numerator
    }

    fn as_minutes(self) -> f64 {
        (self.numerator as f64 / self.denominator as f64) / 60.0
    }
}

/// One balanced station.
#[derive(Debug, Clone, Serialize)]
pub struct StationBalance {
    pub id: String,
    pub machine_type: String,
    /// Operation ids assigned to this station, in assignment order.
    pub operations: Vec<String>,
    /// Sum of the station's operation SMV, in minutes.
    pub cycle_time_minutes: f64,
    /// Per-unit idle relative to the bottleneck station's cycle, in minutes.
    pub idle_time_minutes: f64,
    /// Operator assigned to this station (skill matrix present only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assigned_operator: Option<String>,
    /// The assigned operator's efficiency multiplier on this machine type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operator_efficiency: Option<f64>,
    /// `cycle_time_minutes / operator_efficiency`, the effective station cycle.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_cycle_minutes: Option<f64>,
}

/// The complete line-balance output.
#[derive(Debug, Clone, Serialize)]
pub struct BalanceOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    pub available_shift_minutes: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_daily_output: Option<u64>,
    pub takt_time_minutes: f64,
    pub total_smv_minutes: f64,
    /// `ceil(sum(smv) / takt)`, ignoring precedence and machine constraints.
    pub theoretical_min_stations: u64,
    /// Stations the assignment actually uses.
    pub station_count: u64,
    pub stations: Vec<StationBalance>,
    /// Station id with the largest cycle time (ties: lowest station number).
    pub bottleneck_station: String,
    pub bottleneck_cycle_time_minutes: f64,
    /// `sum(smv) / (stations * bottleneck_cycle_time)`, a fraction in [0, 1].
    pub line_balance_efficiency: f64,
    /// `100 * (1 - line_balance_efficiency)`.
    pub balance_delay_percent: f64,
    /// `available_shift_minutes / bottleneck_cycle_time`, units per shift.
    pub theoretical_max_throughput_per_shift: f64,
    /// Station with the largest effective cycle under the operator assignment
    /// (ties: lowest station number). Skill matrix present only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_bottleneck_station: Option<String>,
    /// The bottleneck effective cycle time in minutes (skill matrix present only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_bottleneck_cycle_time_minutes: Option<f64>,
    /// `available_shift_minutes / effective_bottleneck_cycle_time`, units per
    /// shift achievable with the assigned operators (skill matrix present only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_throughput_per_shift: Option<f64>,
    /// `sum(effective_cycle) / (stations * effective_bottleneck_cycle)`, a
    /// fraction in [0, 1] (skill matrix present only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_balance_efficiency: Option<f64>,
}

/// Validate a duration in minutes and quantize it to whole seconds.
fn positive_seconds(minutes: f64, context: &str) -> Result<i64, BobbinError> {
    if !minutes.is_finite() {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            format!("{} must be a finite number of minutes", context),
        ));
    }
    if minutes <= 0.0 {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            format!("{} must be positive, got {}", context, minutes),
        ));
    }
    let seconds = (minutes * 60.0).round();
    if !seconds.is_finite() || seconds > i64::MAX as f64 {
        return Err(BobbinError::new(
            ErrorCode::ArithmeticOverflow,
            format!("{} exceeds the supported duration range", context),
        ));
    }
    let seconds = seconds as i64;
    if seconds < 1 {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            format!(
                "{} rounds to zero seconds; the model resolution is one second",
                context
            ),
        ));
    }
    Ok(seconds)
}

/// Validate the input and build the trusted operation list, shift length, and
/// exact takt. Rejects cycles, unknown predecessors, and invalid durations at
/// the boundary.
fn resolve_balance(input: &BalanceInput) -> Result<(Vec<Operation>, i64, Takt), BobbinError> {
    if input.operations.is_empty() {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            "at least one operation is required",
        ));
    }
    let shift_seconds = positive_seconds(input.available_shift_minutes, "available_shift_minutes")?;

    let takt = match (input.target_daily_output, input.takt_time_minutes) {
        (Some(_), Some(_)) => {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                "specify either target_daily_output or takt_time_minutes, not both",
            ));
        }
        (None, None) => {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                "specify target_daily_output or takt_time_minutes",
            ));
        }
        (Some(target), None) => {
            if target == 0 {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    "target_daily_output must be positive",
                ));
            }
            Takt {
                numerator: i128::from(shift_seconds),
                denominator: i128::from(target),
            }
        }
        (None, Some(takt_minutes)) => {
            let secs = positive_seconds(takt_minutes, "takt_time_minutes")?;
            Takt {
                numerator: i128::from(secs),
                denominator: 1,
            }
        }
    };

    if let Some(count) = input.station_count {
        if count == 0 {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                "station_count must be positive",
            ));
        }
    }

    // Operations: unique ids, positive SMV, known predecessors.
    let mut operations: Vec<Operation> = Vec::with_capacity(input.operations.len());
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    for op in &input.operations {
        if op.id.is_empty() {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                "operation id must not be empty",
            ));
        }
        if !ids.insert(op.id.as_str()) {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("duplicate operation id '{}'", op.id),
            ));
        }
        if op.machine_type.is_empty() {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("operation '{}' has an empty machine_type", op.id),
            ));
        }
        let smv_seconds = positive_seconds(
            op.smv_minutes,
            &format!("operation '{}' smv_minutes", op.id),
        )?;
        operations.push(Operation {
            id: op.id.clone(),
            smv_seconds,
            machine_type: op.machine_type.clone(),
            predecessors: op.predecessors.clone(),
        });
    }
    for op in &operations {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for pred in &op.predecessors {
            if !ids.contains(pred.as_str()) {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "operation '{}' references unknown predecessor '{}'",
                        op.id, pred
                    ),
                ));
            }
            if !seen.insert(pred.as_str()) {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "operation '{}' lists predecessor '{}' more than once",
                        op.id, pred
                    ),
                ));
            }
        }
    }

    // Acyclicity via Kahn's algorithm, processing ready ids in sorted order so
    // the diagnostic is deterministic.
    let mut indegree: BTreeMap<&str, usize> = BTreeMap::new();
    let mut successors: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for op in &operations {
        indegree.entry(op.id.as_str()).or_insert(0);
        for pred in &op.predecessors {
            successors
                .entry(pred.as_str())
                .or_default()
                .push(op.id.as_str());
            *indegree.get_mut(op.id.as_str()).unwrap() += 1;
        }
    }
    let mut ready: BTreeSet<&str> = indegree
        .iter()
        .filter(|(_, &d)| d == 0)
        .map(|(&id, _)| id)
        .collect();
    let mut processed = 0usize;
    while let Some(&id) = ready.iter().next() {
        ready.remove(id);
        processed += 1;
        if let Some(succs) = successors.get(id) {
            for &s in succs {
                let d = indegree.get_mut(s).unwrap();
                *d -= 1;
                if *d == 0 {
                    ready.insert(s);
                }
            }
        }
    }
    if processed != operations.len() {
        let mut cyclic: Vec<&str> = indegree
            .iter()
            .filter(|(_, &d)| d > 0)
            .map(|(&id, _)| id)
            .collect();
        cyclic.sort_unstable();
        return Err(BobbinError::new(
            ErrorCode::CyclicPrecedence,
            format!(
                "operation precedence graph has a cycle involving: {}",
                cyclic.join(", ")
            ),
        ));
    }

    Ok((operations, shift_seconds, takt))
}

/// Validate a skill multiplier and quantize it to micro-units. It must be
/// finite and positive; unlike a learning-curve efficiency it may exceed 1 (a
/// faster-than-standard operator).
fn multiplier_micro(m: f64, context: &str) -> Result<i64, BobbinError> {
    if !m.is_finite() {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            format!("{} must be a finite efficiency multiplier", context),
        ));
    }
    if m <= 0.0 {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            format!("{} must be positive, got {}", context, m),
        ));
    }
    let micro = (m * EFFICIENCY_SCALE as f64).round();
    if micro < 1.0 {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            format!("{} rounds to zero; the resolution is 1e-6", context),
        ));
    }
    if micro >= i64::MAX as f64 {
        return Err(BobbinError::new(
            ErrorCode::ArithmeticOverflow,
            format!("{} exceeds the supported range", context),
        ));
    }
    Ok(micro as i64)
}

/// A validated operator: machine_type -> multiplier in micro-units.
struct Operator {
    id: String,
    skills: BTreeMap<String, i64>,
}

/// An exact effective cycle time as a rational `num / den` (the common 1e6
/// micro factor cancels in every comparison). `num` is the station's cycle in
/// seconds and `den` the operator's multiplier in micro-units; both fit i64, so
/// the i128 cross-multiplication can never overflow.
#[derive(Clone, Copy)]
struct Eff {
    num: i128,
    den: i128,
}

impl Eff {
    fn le(self, other: Eff) -> bool {
        self.num * other.den <= other.num * self.den
    }
    fn lt(self, other: Eff) -> bool {
        self.num * other.den < other.num * self.den
    }
    fn eq(self, other: Eff) -> bool {
        self.num * other.den == other.num * self.den
    }
    fn seconds(self) -> f64 {
        self.num as f64 * EFFICIENCY_SCALE as f64 / self.den as f64
    }
    fn minutes(self) -> f64 {
        self.seconds() / 60.0
    }
}

/// One station's operator assignment for the report.
struct OperatorAssignment {
    id: String,
    efficiency: f64,
    effective_cycle_minutes: f64,
}

/// The full operator assignment and its effective line metrics.
struct Assignment {
    per_station: Vec<OperatorAssignment>,
    effective_bottleneck_station: String,
    effective_bottleneck_cycle_time_minutes: f64,
    effective_throughput_per_shift: f64,
    effective_balance_efficiency: f64,
}

/// Maximum bipartite matching of the given station roots to operators, using
/// only edges whose effective cycle is within `threshold` and operators not
/// already `used`. Kuhn's augmenting-path algorithm; adjacency is in operator-id
/// order so the matching is deterministic. Returns true when every root matches.
fn match_stations(
    roots: &[usize],
    adj: &[Vec<(usize, Eff)>],
    used: &[bool],
    threshold: Eff,
) -> bool {
    fn augment(
        s: usize,
        adj: &[Vec<(usize, Eff)>],
        used: &[bool],
        threshold: Eff,
        match_op: &mut [Option<usize>],
        seen: &mut [bool],
    ) -> bool {
        for &(o, eff) in &adj[s] {
            if used[o] || seen[o] || !eff.le(threshold) {
                continue;
            }
            seen[o] = true;
            let free = match match_op[o] {
                None => true,
                Some(prev) => augment(prev, adj, used, threshold, match_op, seen),
            };
            if free {
                match_op[o] = Some(s);
                return true;
            }
        }
        false
    }
    let mut match_op: Vec<Option<usize>> = vec![None; used.len()];
    for &s in roots {
        let mut seen = vec![false; used.len()];
        if !augment(s, adj, used, threshold, &mut match_op, &mut seen) {
            return false;
        }
    }
    true
}

/// A diagnostic for an infeasible operator assignment: too few operators overall,
/// or a machine_type with fewer skilled operators than stations needing it.
fn infeasible_operator_message(stations: &[(&str, i64)], operators: &[Operator]) -> String {
    if operators.len() < stations.len() {
        return format!(
            "not enough operators: {} stations need staffing but only {} operators are available",
            stations.len(),
            operators.len()
        );
    }
    let mut need: BTreeMap<&str, usize> = BTreeMap::new();
    for &(m, _) in stations {
        *need.entry(m).or_insert(0) += 1;
    }
    let mut have: BTreeMap<&str, usize> = BTreeMap::new();
    for op in operators {
        for m in op.skills.keys() {
            *have.entry(m.as_str()).or_insert(0) += 1;
        }
    }
    for (m, &n) in &need {
        let h = have.get(m).copied().unwrap_or(0);
        if h < n {
            return format!(
                "not enough qualified operators for machine_type '{}': {} stations need it but only {} operators are skilled",
                m, n, h
            );
        }
    }
    "no feasible operator-to-station assignment exists".to_string()
}

/// Assign one qualified operator to every balanced station, minimizing the
/// bottleneck effective cycle time (`station_cycle / operator_efficiency`).
///
/// Exact and deterministic: the minimax threshold is the smallest candidate
/// effective cycle admitting a perfect matching (binary search over the sorted
/// candidate rationals, each tested by bipartite matching). Among all optimal
/// assignments the lexicographically smallest by (station order, operator id) is
/// chosen, so equal-effective operators tie-break on the lower id. Fails loudly
/// with `InfeasibleBalance` when the stations cannot all be staffed.
fn assign_operators(
    input_operators: &[OperatorInput],
    stations: &[(&str, i64)],
    shift_seconds: i64,
) -> Result<Assignment, BobbinError> {
    // Validate operators into trusted micro-unit skills, sorted by id.
    let mut operators: Vec<Operator> = Vec::with_capacity(input_operators.len());
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    for op in input_operators {
        if op.id.is_empty() {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                "operator id must not be empty",
            ));
        }
        if !ids.insert(op.id.as_str()) {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("duplicate operator id '{}'", op.id),
            ));
        }
        let mut skills: BTreeMap<String, i64> = BTreeMap::new();
        for (machine, &m) in &op.skills {
            if machine.is_empty() {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!("operator '{}' has an empty skill machine_type", op.id),
                ));
            }
            let context = format!("operator '{}' skill '{}'", op.id, machine);
            skills.insert(machine.clone(), multiplier_micro(m, &context)?);
        }
        operators.push(Operator {
            id: op.id.clone(),
            skills,
        });
    }
    operators.sort_by(|a, b| a.id.cmp(&b.id));

    let n = stations.len();
    let m = operators.len();

    // Adjacency: per station, the qualified operators in id order with the exact
    // effective cycle each would produce.
    let mut adj: Vec<Vec<(usize, Eff)>> = vec![Vec::new(); n];
    for (s, &(machine, load)) in stations.iter().enumerate() {
        for (o, op) in operators.iter().enumerate() {
            if let Some(&micro) = op.skills.get(machine) {
                adj[s].push((
                    o,
                    Eff {
                        num: i128::from(load),
                        den: i128::from(micro),
                    },
                ));
            }
        }
    }

    // Candidate minimax thresholds: every achievable effective cycle, sorted
    // ascending and deduplicated by exact rational equality.
    let mut thresholds: Vec<Eff> = adj.iter().flat_map(|v| v.iter().map(|&(_, e)| e)).collect();
    thresholds.sort_by(|a, b| {
        if a.lt(*b) {
            Ordering::Less
        } else if a.eq(*b) {
            Ordering::Equal
        } else {
            Ordering::Greater
        }
    });
    thresholds.dedup_by(|a, b| a.eq(*b));

    let all_roots: Vec<usize> = (0..n).collect();
    let none_used = vec![false; m];
    let feasible_at = |t: Eff| match_stations(&all_roots, &adj, &none_used, t);

    if thresholds.is_empty() || !feasible_at(*thresholds.last().unwrap()) {
        return Err(BobbinError::new(
            ErrorCode::InfeasibleBalance,
            infeasible_operator_message(stations, &operators),
        ));
    }

    // Binary search the smallest feasible threshold (feasibility is monotone).
    let mut lo = 0usize;
    let mut hi = thresholds.len() - 1;
    while lo < hi {
        let mid = (lo + hi) / 2;
        if feasible_at(thresholds[mid]) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let t_opt = thresholds[lo];

    // Canonical optimal assignment: station by station, take the lowest-id
    // operator that still admits a perfect matching of the remaining stations.
    let mut assigned: Vec<Option<usize>> = vec![None; n];
    let mut used = vec![false; m];
    for s in 0..n {
        let remaining: Vec<usize> = (s + 1..n).collect();
        let mut chosen = None;
        for &(o, eff) in &adj[s] {
            if used[o] || !eff.le(t_opt) {
                continue;
            }
            used[o] = true;
            if match_stations(&remaining, &adj, &used, t_opt) {
                assigned[s] = Some(o);
                chosen = Some(o);
                break;
            }
            used[o] = false;
        }
        if chosen.is_none() {
            return Err(BobbinError::new(
                ErrorCode::InfeasibleBalance,
                infeasible_operator_message(stations, &operators),
            ));
        }
    }

    // Effective metrics from the assignment.
    let mut per_station: Vec<OperatorAssignment> = Vec::with_capacity(n);
    let mut eff_cycles: Vec<Eff> = Vec::with_capacity(n);
    for s in 0..n {
        let o = assigned[s].unwrap();
        let op = &operators[o];
        let micro = *op
            .skills
            .get(stations[s].0)
            .expect("qualified by construction");
        let eff = Eff {
            num: i128::from(stations[s].1),
            den: i128::from(micro),
        };
        per_station.push(OperatorAssignment {
            id: op.id.clone(),
            efficiency: micro as f64 / EFFICIENCY_SCALE as f64,
            effective_cycle_minutes: eff.minutes(),
        });
        eff_cycles.push(eff);
    }
    let mut bn_idx = 0;
    for s in 1..n {
        if eff_cycles[bn_idx].lt(eff_cycles[s]) {
            bn_idx = s;
        }
    }
    let bn_seconds = eff_cycles[bn_idx].seconds();
    let sum_eff_seconds: f64 = eff_cycles.iter().map(|e| e.seconds()).sum();

    Ok(Assignment {
        per_station,
        effective_bottleneck_station: format!("S{}", bn_idx + 1),
        effective_bottleneck_cycle_time_minutes: eff_cycles[bn_idx].minutes(),
        effective_throughput_per_shift: shift_seconds as f64 / bn_seconds,
        effective_balance_efficiency: sum_eff_seconds / (n as f64 * bn_seconds),
    })
}

/// Balance the line: validate, then assign operations to stations with RPW.
pub fn balance(input: &BalanceInput) -> Result<BalanceOutput, BobbinError> {
    let (operations, shift_seconds, takt) = resolve_balance(input)?;

    // An operation longer than the takt can never complete within one cycle at
    // any station: the line cannot meet the target. Fail loudly.
    for op in &operations {
        if !takt.fits(i128::from(op.smv_seconds)) {
            return Err(BobbinError::new(
                ErrorCode::InfeasibleBalance,
                format!(
                    "operation '{}' needs {:.3} min but the takt is {:.3} min; no station can complete it within one cycle",
                    op.id,
                    op.smv_seconds as f64 / 60.0,
                    takt.as_minutes()
                ),
            ));
        }
    }

    let by_id: BTreeMap<&str, &Operation> = operations.iter().map(|o| (o.id.as_str(), o)).collect();

    // Precedence edges: direct successors per operation, and indegrees.
    let mut successors: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut indegree: BTreeMap<&str, usize> = BTreeMap::new();
    for op in &operations {
        indegree.entry(op.id.as_str()).or_insert(0);
        for pred in &op.predecessors {
            successors
                .entry(pred.as_str())
                .or_default()
                .push(op.id.as_str());
            *indegree.get_mut(op.id.as_str()).unwrap() += 1;
        }
    }

    // Topological order (Kahn, ready ids in sorted order for determinism).
    let mut topo: Vec<&str> = Vec::with_capacity(operations.len());
    {
        let mut indeg = indegree.clone();
        let mut ready: BTreeSet<&str> = indeg
            .iter()
            .filter(|(_, &d)| d == 0)
            .map(|(&id, _)| id)
            .collect();
        while let Some(&id) = ready.iter().next() {
            ready.remove(id);
            topo.push(id);
            if let Some(succs) = successors.get(id) {
                for &s in succs {
                    let d = indeg.get_mut(s).unwrap();
                    *d -= 1;
                    if *d == 0 {
                        ready.insert(s);
                    }
                }
            }
        }
    }

    // Transitive successor sets, memoized in reverse topological order. The
    // positional weight of an operation is its own SMV plus the SMV of every
    // operation that must follow it (Helgeson & Birnie). Unioning successor
    // sets counts a shared descendant once, not once per path.
    let mut reach: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut weight: BTreeMap<&str, i128> = BTreeMap::new();
    for &id in topo.iter().rev() {
        let op = by_id[id];
        let mut set: BTreeSet<&str> = BTreeSet::new();
        if let Some(succs) = successors.get(id) {
            for &s in succs {
                set.insert(s);
                if let Some(rs) = reach.get(s) {
                    set.extend(rs.iter().copied());
                }
            }
        }
        let mut w = i128::from(op.smv_seconds);
        for &s in &set {
            w += i128::from(by_id[s].smv_seconds);
        }
        reach.insert(id, set);
        weight.insert(id, w);
    }

    // Rank: positional weight descending, then SMV descending, then id
    // ascending. A predecessor always outweighs its successors (its successor
    // set strictly contains theirs), so predecessors rank first.
    let mut ranked: Vec<&Operation> = operations.iter().collect();
    ranked.sort_by(|a, b| {
        weight[b.id.as_str()]
            .cmp(&weight[a.id.as_str()])
            .then(b.smv_seconds.cmp(&a.smv_seconds))
            .then(a.id.cmp(&b.id))
    });

    // First-fit assignment honoring precedence, machine compatibility, and
    // the exact takt capacity.
    struct StationAcc<'a> {
        machine_type: &'a str,
        load_seconds: i64,
        ops: Vec<&'a str>,
    }
    let mut stations: Vec<StationAcc> = Vec::new();
    let mut station_of: BTreeMap<&str, usize> = BTreeMap::new();
    for op in &ranked {
        let min_station = op
            .predecessors
            .iter()
            .map(|p| station_of[p.as_str()])
            .max()
            .unwrap_or(0);
        let mut placed = false;
        for (idx, st) in stations.iter_mut().enumerate().skip(min_station) {
            if st.machine_type != op.machine_type {
                continue;
            }
            let new_load = i128::from(st.load_seconds) + i128::from(op.smv_seconds);
            if !takt.fits(new_load) {
                continue;
            }
            st.load_seconds += op.smv_seconds;
            st.ops.push(op.id.as_str());
            station_of.insert(op.id.as_str(), idx);
            placed = true;
            break;
        }
        if !placed {
            station_of.insert(op.id.as_str(), stations.len());
            stations.push(StationAcc {
                machine_type: op.machine_type.as_str(),
                load_seconds: op.smv_seconds,
                ops: vec![op.id.as_str()],
            });
        }
    }

    if let Some(limit) = input.station_count {
        if stations.len() as u64 > limit {
            return Err(BobbinError::new(
                ErrorCode::InfeasibleBalance,
                format!(
                    "station_count {} is infeasible: the RPW heuristic assignment needs {} stations",
                    limit,
                    stations.len()
                ),
            ));
        }
    }

    // Metrics. The bottleneck station has the largest cycle time; ties break
    // on the lowest station number for determinism.
    let total_seconds: i128 = operations.iter().map(|o| i128::from(o.smv_seconds)).sum();
    let bottleneck_idx = stations
        .iter()
        .enumerate()
        .max_by(|(ia, a), (ib, b)| a.load_seconds.cmp(&b.load_seconds).then(ib.cmp(ia)))
        .map(|(i, _)| i)
        .expect("at least one station");
    let bottleneck_seconds = stations[bottleneck_idx].load_seconds;
    let station_count = stations.len() as u64;

    // Theoretical minimum stations: ceil(total / takt), exact integers.
    let theoretical_min =
        ((total_seconds * takt.denominator + takt.numerator - 1) / takt.numerator) as u64;

    let denominator = station_count as f64 * bottleneck_seconds as f64;
    let efficiency = total_seconds as f64 / denominator;
    let balance_delay_percent = (1.0 - efficiency) * 100.0;
    let throughput = shift_seconds as f64 / bottleneck_seconds as f64;

    // Operator skill matrix: assign one qualified operator per station,
    // minimizing the bottleneck effective cycle. Absent, nothing changes.
    let assignment = match &input.operators {
        None => None,
        Some(ops) => {
            let station_info: Vec<(&str, i64)> = stations
                .iter()
                .map(|st| (st.machine_type, st.load_seconds))
                .collect();
            Some(assign_operators(ops, &station_info, shift_seconds)?)
        }
    };

    let station_balances: Vec<StationBalance> = stations
        .iter()
        .enumerate()
        .map(|(i, st)| {
            let op = assignment.as_ref().map(|a| &a.per_station[i]);
            StationBalance {
                id: format!("S{}", i + 1),
                machine_type: st.machine_type.to_owned(),
                operations: st.ops.iter().map(|s| (*s).to_owned()).collect(),
                cycle_time_minutes: st.load_seconds as f64 / 60.0,
                idle_time_minutes: (bottleneck_seconds - st.load_seconds) as f64 / 60.0,
                assigned_operator: op.map(|o| o.id.clone()),
                operator_efficiency: op.map(|o| o.efficiency),
                effective_cycle_minutes: op.map(|o| o.effective_cycle_minutes),
            }
        })
        .collect();

    Ok(BalanceOutput {
        style: input.style.clone(),
        available_shift_minutes: shift_seconds as f64 / 60.0,
        target_daily_output: input.target_daily_output,
        takt_time_minutes: takt.as_minutes(),
        total_smv_minutes: total_seconds as f64 / 60.0,
        theoretical_min_stations: theoretical_min,
        station_count,
        stations: station_balances,
        bottleneck_station: format!("S{}", bottleneck_idx + 1),
        bottleneck_cycle_time_minutes: bottleneck_seconds as f64 / 60.0,
        line_balance_efficiency: efficiency,
        balance_delay_percent,
        theoretical_max_throughput_per_shift: throughput,
        effective_bottleneck_station: assignment
            .as_ref()
            .map(|a| a.effective_bottleneck_station.clone()),
        effective_bottleneck_cycle_time_minutes: assignment
            .as_ref()
            .map(|a| a.effective_bottleneck_cycle_time_minutes),
        effective_throughput_per_shift: assignment
            .as_ref()
            .map(|a| a.effective_throughput_per_shift),
        effective_balance_efficiency: assignment.as_ref().map(|a| a.effective_balance_efficiency),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(id: &str, smv: f64, machine: &str, preds: &[&str]) -> OperationInput {
        OperationInput {
            id: id.into(),
            name: id.into(),
            smv_minutes: smv,
            machine_type: machine.into(),
            predecessors: preds.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn positional_weight_counts_each_successor_once() {
        // x -> p, x -> q, p -> r, q -> r: r is a shared descendant of x. The
        // correct weight of x is x+p+q+r = 4 min; double-counting r through
        // both p and q would inflate it to 5 min and wrongly rank x ahead of
        // the independent chain y -> z (weight 4.5 min). With a 10-min takt
        // everything packs into one station, so the assignment order reveals
        // the ranking: y must come first.
        let input = BalanceInput {
            style: None,
            operations: vec![
                op("x", 1.0, "m", &[]),
                op("p", 1.0, "m", &["x"]),
                op("q", 1.0, "m", &["x"]),
                op("r", 1.0, "m", &["p", "q"]),
                op("y", 1.0, "m", &[]),
                op("z", 3.5, "m", &["y"]),
            ],
            available_shift_minutes: 480.0,
            target_daily_output: Some(48),
            takt_time_minutes: None,
            station_count: None,
            operators: None,
        };
        let out = balance(&input).unwrap();
        assert_eq!(out.station_count, 1);
        assert_eq!(
            out.stations[0].operations,
            vec!["y", "x", "z", "p", "q", "r"]
        );
    }

    #[test]
    fn takt_comparison_is_exact_not_float() {
        // 480 min / 7 units is a repeating takt; an operation of exactly the
        // takt must fit, and one second more must not.
        let takt = Takt {
            numerator: 480 * 60,
            denominator: 7,
        };
        let exact = (480 * 60) / 7; // floor seconds of the takt
        assert!(takt.fits(i128::from(exact)));
        assert!(!takt.fits(i128::from(exact) + 1));
    }
}
