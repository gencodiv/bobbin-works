//! Overtime cost vs late-penalty analyzer.
//!
//! `overtime_plan` compares the baseline schedule (zero overtime) against
//! shift extensions granted to resources that declare an overtime allowance,
//! and reports the exact cost trade-off: overtime hours and cost against late
//! penalty saved. Every candidate extension is evaluated by re-running the
//! real scheduler on a cloned model with a resource-specific overtime
//! fragment appended after the resource's last shift of the production date
//! — never by an estimate — so all reported instants, tardiness values, and
//! costs are exact consequences of the interval engine.
//!
//! Search: a deterministic greedy minute-wise coordinate ascent over
//! (resource, production date) pairs, followed by a reduction pass and an
//! exact verification pass. The final plan is coordinate-wise minimal:
//! removing one minute from any granted extension strictly worsens total
//! tardiness or total late penalty (or makes the schedule infeasible),
//! checked by exact re-scheduling. This is a verified local minimum, not a
//! claim of global optimality over all extension vectors.
//!
//! Tardiness of an order is measured on its last released unit's completion
//! (the final route step end, tails included). Deferred units have no
//! completion instant inside the horizon; they are reported separately and
//! do not enter tardiness. Orders without `due_at` carry no tardiness.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Serialize;

use crate::error::{BobbinError, ErrorCode};
use crate::model::Resolved;
use crate::schedule::{schedule, OperationRecord, ScheduleOutput};

/// One granted shift extension: the resource's last shift on the production
/// date ends `minutes` later than nominal.
#[derive(Debug, Clone, Serialize)]
pub struct OvertimeExtension {
    pub resource: String,
    pub production_date: NaiveDate,
    pub minutes: i64,
}

/// One order's due-date picture in a scenario. `completion` is the last
/// released unit's final operation end (`null` when nothing was released);
/// `tardiness_seconds` and `late_penalty` are `null` without a due instant or
/// a completion.
#[derive(Debug, Clone, Serialize)]
pub struct OvertimeOrderReport {
    pub product: String,
    pub due_at: Option<DateTime<Utc>>,
    pub completion: Option<DateTime<Utc>>,
    pub released_quantity: u64,
    pub deferred_quantity: u64,
    pub tardiness_seconds: Option<i64>,
    pub late_penalty_per_hour: Option<f64>,
    pub late_penalty: Option<f64>,
}

/// One evaluated scenario (baseline or extended).
#[derive(Debug, Clone, Serialize)]
pub struct OvertimeScenario {
    /// First drum operation start to the last operation end, exact seconds;
    /// `0` when nothing was scheduled.
    pub makespan_seconds: i64,
    pub orders: Vec<OvertimeOrderReport>,
    pub total_tardiness_seconds: i64,
    pub total_late_penalty: f64,
}

/// Overtime granted to one resource and its cost. Resources with an allowance
/// but no granted extension report zero minutes and zero cost.
#[derive(Debug, Clone, Serialize)]
pub struct OvertimeResourceCost {
    pub resource: String,
    pub extensions: Vec<OvertimeExtension>,
    pub total_overtime_minutes: i64,
    pub overtime_hours: f64,
    pub overtime_cost_per_hour: f64,
    pub overtime_cost: f64,
}

/// The complete baseline-vs-extended overtime analysis.
#[derive(Debug, Clone, Serialize)]
pub struct OvertimePlan {
    pub site: String,
    pub zone: String,
    pub baseline: OvertimeScenario,
    pub extended: OvertimeScenario,
    /// Per-resource granted extensions and cost, in resource name order.
    pub overtime: Vec<OvertimeResourceCost>,
    pub total_overtime_minutes: i64,
    pub total_overtime_cost: f64,
    /// Baseline late penalty minus extended late penalty.
    pub penalty_saved: f64,
    /// `total_overtime_cost - penalty_saved`; negative means the plan saves
    /// money overall.
    pub net_cost_delta: f64,
    /// True when every granted minute was verified necessary by exact
    /// re-scheduling (removing it worsens the objective or is infeasible).
    pub verified_minimal: bool,
}

/// The objective minimized by the search: total tardiness first, total late
/// penalty second. True when `a` is strictly better than `b`.
fn better(a: &OvertimeScenario, b: &OvertimeScenario) -> bool {
    a.total_tardiness_seconds < b.total_tardiness_seconds
        || (a.total_tardiness_seconds == b.total_tardiness_seconds
            && a.total_late_penalty < b.total_late_penalty)
}

/// Evaluate one extension vector by extending the cloned model's shift
/// instances and re-running the exact scheduler.
fn evaluate(
    resolved: &Resolved,
    extensions: &BTreeMap<(String, NaiveDate), i64>,
) -> Result<OvertimeScenario, BobbinError> {
    let mut modified = resolved.clone();
    for ((resource, date), &minutes) in extensions {
        if minutes <= 0 {
            continue;
        }
        // The resource's last shift on the production date: latest end, then
        // latest start, then instance order (deterministic ties).
        let mut best: Option<usize> = None;
        for (i, s) in modified.shift_instances.iter().enumerate() {
            if s.production_date != *date || !s.resources.iter().any(|r| r == resource) {
                continue;
            }
            best = Some(match best {
                None => i,
                Some(b) => {
                    let sb = &modified.shift_instances[b];
                    if (s.end, s.start) > (sb.end, sb.start) {
                        i
                    } else {
                        b
                    }
                }
            });
        }
        let Some(i) = best else { continue };
        let overflow = || {
            BobbinError::new(
                ErrorCode::ArithmeticOverflow,
                format!(
                    "overtime extension for '{}' on {} exceeds the supported time range",
                    resource, date
                ),
            )
            .resource(resource)
        };
        let delta = Duration::try_minutes(minutes).ok_or_else(overflow)?;
        let base = modified.shift_instances[i].clone();
        let end = base.end.checked_add_signed(delta).ok_or_else(overflow)?;
        // A shift instance can cover several resources; overtime is granted
        // to one resource only. Append a resource-specific overtime fragment
        // after the last shift instead of widening the shared instance, so
        // the other resources' calendars stay nominal.
        modified
            .shift_instances
            .push(crate::calendar::ShiftInstance {
                pattern: base.pattern.clone(),
                production_date: *date,
                start: base.end,
                end,
                crosses_dst: false,
                nominal_minutes: minutes,
                actual_minutes: minutes,
                resources: vec![resource.clone()],
            });
    }
    let output = schedule(&modified)?;
    scenario(resolved, &output)
}

/// Project a schedule output into the due-date scenario report.
fn scenario(resolved: &Resolved, output: &ScheduleOutput) -> Result<OvertimeScenario, BobbinError> {
    let mut orders: Vec<OvertimeOrderReport> = Vec::new();
    let mut total_tardiness_seconds: i64 = 0;
    let mut total_late_penalty = 0.0_f64;
    for product in &resolved.sequence {
        let route = &resolved.products[product].route;
        let final_resource = &route.last().expect("route validated non-empty").resource;
        let final_ops: Vec<&OperationRecord> = if route.len() == 1 {
            output
                .drum
                .operations
                .iter()
                .filter(|o| &o.product == product)
                .collect()
        } else {
            output
                .downstream
                .iter()
                .find(|t| &t.resource == final_resource)
                .map(|t| {
                    t.operations
                        .iter()
                        .filter(|o| &o.product == product)
                        .collect()
                })
                .unwrap_or_default()
        };
        let completion = final_ops.iter().map(|o| o.end).max();
        let released_quantity: u64 = output
            .drum
            .operations
            .iter()
            .filter(|o| &o.product == product)
            .map(|o| o.units)
            .sum();
        let deferred_quantity: u64 = output
            .deferred
            .iter()
            .filter(|d| &d.product == product)
            .map(|d| d.quantity)
            .sum();
        let due = resolved.due.get(product);
        let tardiness_seconds = match (due, completion) {
            (Some(d), Some(c)) => Some((c - d.due_at).num_seconds().max(0)),
            _ => None,
        };
        let late_penalty = match (tardiness_seconds, due) {
            (Some(t), Some(d)) => {
                let penalty = t as f64 / 3600.0 * d.late_penalty_per_hour;
                if !penalty.is_finite() {
                    return Err(BobbinError::new(
                        ErrorCode::ArithmeticOverflow,
                        format!(
                            "late penalty for '{}' overflows finite monetary range",
                            product
                        ),
                    ));
                }
                Some(penalty)
            }
            _ => None,
        };
        if let Some(t) = tardiness_seconds {
            total_tardiness_seconds = total_tardiness_seconds.checked_add(t).ok_or_else(|| {
                BobbinError::new(
                    ErrorCode::ArithmeticOverflow,
                    "total tardiness overflows the supported range",
                )
            })?;
        }
        if let Some(p) = late_penalty {
            total_late_penalty += p;
            if !total_late_penalty.is_finite() {
                return Err(BobbinError::new(
                    ErrorCode::ArithmeticOverflow,
                    "total late penalty overflows finite monetary range",
                ));
            }
        }
        orders.push(OvertimeOrderReport {
            product: product.clone(),
            due_at: due.map(|d| d.due_at),
            completion,
            released_quantity,
            deferred_quantity,
            tardiness_seconds,
            late_penalty_per_hour: due.map(|d| d.late_penalty_per_hour),
            late_penalty,
        });
    }
    let first = output.drum.operations.iter().map(|o| o.start).min();
    let last = output
        .drum
        .operations
        .iter()
        .map(|o| o.end)
        .chain(
            output
                .downstream
                .iter()
                .flat_map(|t| t.operations.iter().map(|o| o.end)),
        )
        .max();
    let makespan_seconds = match (first, last) {
        (Some(s), Some(e)) => (e - s).num_seconds(),
        _ => 0,
    };
    Ok(OvertimeScenario {
        makespan_seconds,
        orders,
        total_tardiness_seconds,
        total_late_penalty,
    })
}

/// Propagate arithmetic overflow errors while skipping infeasible schedules
/// (such as a bottleneck moving to a middle operation under an extension).
fn eval_candidate(
    resolved: &Resolved,
    cand: &BTreeMap<(String, NaiveDate), i64>,
) -> Result<Option<OvertimeScenario>, BobbinError> {
    match evaluate(resolved, cand) {
        Ok(ev) => Ok(Some(ev)),
        Err(e) if e.code == ErrorCode::ArithmeticOverflow => Err(e),
        Err(_) => Ok(None),
    }
}

/// Deterministic ascending probe steps up to `max_step`.
fn probe_steps(min_step: i64, max_step: i64) -> Vec<i64> {
    const LADDER: [i64; 9] = [1, 2, 5, 10, 15, 30, 60, 120, 240];
    let mut steps: Vec<i64> = LADDER
        .into_iter()
        .filter(|&s| s >= min_step && s < max_step)
        .collect();
    if max_step >= min_step {
        steps.push(max_step);
    }
    steps
}

/// Apply `step` minutes (clamped to each pair's remaining headroom) to every
/// pair in `targets`, returning the new extension map and total minutes added.
fn apply_step(
    ext: &BTreeMap<(String, NaiveDate), i64>,
    caps: &BTreeMap<(String, NaiveDate), i64>,
    targets: &[(String, NaiveDate)],
    step: i64,
) -> (BTreeMap<(String, NaiveDate), i64>, i64) {
    let mut cand = ext.clone();
    let mut added = 0_i64;
    for pair in targets {
        let granted = ext.get(pair).copied().unwrap_or(0);
        let headroom = caps[pair] - granted;
        let delta = step.min(headroom);
        if delta > 0 {
            cand.insert(pair.clone(), granted + delta);
            added += delta;
        }
    }
    (cand, added)
}

/// Analyze overtime cost against late penalty for a resolved input.
///
/// The baseline is the unmodified schedule. When it is already on time (or no
/// resource declares an allowance), the extended plan equals the baseline at
/// zero overtime cost. Otherwise the search grants minutes by deterministic
/// exact re-scheduling: single-minute single-resource steps first, with
/// multi-minute and synchronized same-date multi-resource plateau escapes when
/// no single minute improves the objective (e.g. balanced multi-station lines
/// or discrete unit thresholds), followed by a coordinate-wise reduction pass
/// and an exact verification pass.
pub fn overtime_plan(resolved: &Resolved) -> Result<OvertimePlan, BobbinError> {
    let baseline = evaluate(resolved, &BTreeMap::new())?;

    // Candidate pairs: every production date on which an allowance resource
    // has a shift, bounded by the per-day cap. BTreeMap order is the
    // deterministic tie-break (resource name, then date).
    let mut caps: BTreeMap<(String, NaiveDate), i64> = BTreeMap::new();
    for ot in &resolved.overtime {
        if ot.max_overtime_minutes_per_day <= 0 {
            continue;
        }
        for s in &resolved.shift_instances {
            if s.resources.iter().any(|r| r == &ot.resource) {
                caps.entry((ot.resource.clone(), s.production_date))
                    .or_insert(ot.max_overtime_minutes_per_day);
            }
        }
    }
    let pairs: Vec<(String, NaiveDate)> = caps.keys().cloned().collect();
    let mut dates: Vec<NaiveDate> = pairs.iter().map(|(_, d)| *d).collect();
    dates.sort();
    dates.dedup();

    let mut ext: BTreeMap<(String, NaiveDate), i64> = BTreeMap::new();
    let mut current = baseline.clone();
    if current.total_tardiness_seconds > 0 && !pairs.is_empty() {
        // Greedy ascent: every accepted iteration strictly increases total
        // granted minutes (bounded by the summed per-day caps) and strictly
        // improves the objective, guaranteeing termination.
        loop {
            // Stage 1: fast +1 minute single-resource coordinate step.
            let mut best: Option<(usize, OvertimeScenario)> = None;
            for (idx, pair) in pairs.iter().enumerate() {
                let granted = ext.get(pair).copied().unwrap_or(0);
                if granted >= caps[pair] {
                    continue;
                }
                let mut cand = ext.clone();
                cand.insert(pair.clone(), granted + 1);
                let Some(ev) = eval_candidate(resolved, &cand)? else {
                    continue;
                };
                if !better(&ev, &current) {
                    continue;
                }
                let take = match &best {
                    None => true,
                    Some((bidx, bev)) => better(&ev, bev) || (!better(bev, &ev) && idx < *bidx),
                };
                if take {
                    best = Some((idx, ev));
                }
            }
            if let Some((idx, ev)) = best {
                *ext.entry(pairs[idx].clone()).or_insert(0) += 1;
                current = ev;
                if current.total_tardiness_seconds == 0 {
                    break;
                }
                continue;
            }

            // Stage 2: plateau escape when no +1 single-resource move improves
            // the objective. Probes larger single-pair steps and synchronized
            // same-date multi-resource steps (required when a balanced multi-
            // station line must extend multiple stations together).
            struct JumpCandidate {
                targets: Vec<(String, NaiveDate)>,
                step: i64,
                added: i64,
                multi: bool,
                order_key: usize,
                ev: OvertimeScenario,
            }
            let mut best_jump: Option<JumpCandidate> = None;
            let mut consider_jump = |targets: Vec<(String, NaiveDate)>,
                                     step: i64,
                                     multi: bool,
                                     order_key: usize|
             -> Result<(), BobbinError> {
                let (cand, added) = apply_step(&ext, &caps, &targets, step);
                if added == 0 {
                    return Ok(());
                }
                let Some(ev) = eval_candidate(resolved, &cand)? else {
                    return Ok(());
                };
                if !better(&ev, &current) {
                    return Ok(());
                }
                let take = match &best_jump {
                    None => true,
                    Some(b) => {
                        better(&ev, &b.ev)
                            || (!better(&b.ev, &ev)
                                && (added, multi, order_key) < (b.added, b.multi, b.order_key))
                    }
                };
                if take {
                    best_jump = Some(JumpCandidate {
                        targets,
                        step,
                        added,
                        multi,
                        order_key,
                        ev,
                    });
                }
                Ok(())
            };

            // (2a) Single-pair multi-minute jumps (step >= 2).
            for (idx, pair) in pairs.iter().enumerate() {
                let granted = ext.get(pair).copied().unwrap_or(0);
                let headroom = caps[pair] - granted;
                if headroom <= 1 {
                    continue;
                }
                for step in probe_steps(2, headroom) {
                    consider_jump(vec![pair.clone()], step, false, idx)?;
                }
            }

            // (2b) Synchronized same-date multi-resource moves.
            for (didx, &date) in dates.iter().enumerate() {
                let active: Vec<(String, NaiveDate)> = pairs
                    .iter()
                    .filter(|p| p.1 == date && ext.get(*p).copied().unwrap_or(0) < caps[*p])
                    .cloned()
                    .collect();
                if active.len() < 2 {
                    continue;
                }
                let max_headroom = active
                    .iter()
                    .map(|p| caps[p] - ext.get(p).copied().unwrap_or(0))
                    .max()
                    .unwrap_or(0);
                for step in probe_steps(1, max_headroom) {
                    consider_jump(active.clone(), step, true, didx)?;
                }
            }

            let Some(mut jump) = best_jump else { break };

            // Heuristic binary-search refinement to shrink the chosen jump
            // downward while preserving or improving the objective. Because
            // releasing previously deferred units can make tardiness
            // non-monotone in extension size, this is a deterministic halving
            // heuristic rather than an exhaustive search for the earliest
            // equally effective step.
            if jump.step > 1 {
                let mut lo = 1_i64;
                let mut hi = jump.step;
                let mut best_cand = apply_step(&ext, &caps, &jump.targets, hi).0;
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    let (cand, added) = apply_step(&ext, &caps, &jump.targets, mid);
                    if added > 0 {
                        if let Some(ev) = eval_candidate(resolved, &cand)? {
                            if !better(&jump.ev, &ev) {
                                hi = mid;
                                jump.ev = ev;
                                best_cand = cand;
                                continue;
                            }
                        }
                    }
                    lo = mid + 1;
                }
                ext = best_cand;
                current = jump.ev;
            } else {
                let (cand, _) = apply_step(&ext, &caps, &jump.targets, jump.step);
                ext = cand;
                current = jump.ev;
            }

            if current.total_tardiness_seconds == 0 {
                break;
            }
        }

        // Reduction pass: drop any granted minute whose removal does not
        // worsen the objective (a plateau the ascent stepped onto). Uses
        // coarse-to-fine decrements and finishes with exhaustive -1 checks.
        loop {
            let mut changed = false;
            for pair in pairs.iter().rev() {
                let mut granted = ext.get(pair).copied().unwrap_or(0);
                if granted == 0 {
                    continue;
                }
                for step in [60_i64, 30, 15, 5, 1] {
                    while granted >= step {
                        let mut cand = ext.clone();
                        cand.insert(pair.clone(), granted - step);
                        match eval_candidate(resolved, &cand)? {
                            Some(ev) if !better(&current, &ev) => {
                                ext = cand;
                                current = ev;
                                granted -= step;
                                changed = true;
                            }
                            _ => break,
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    // Verification: every granted minute must be necessary — removing it
    // strictly worsens the objective, or the reduced schedule is infeasible.
    let mut verified_minimal = true;
    for pair in &pairs {
        let granted = ext.get(pair).copied().unwrap_or(0);
        if granted == 0 {
            continue;
        }
        let mut cand = ext.clone();
        cand.insert(pair.clone(), granted - 1);
        if let Some(ev) = eval_candidate(resolved, &cand)? {
            if !better(&current, &ev) {
                verified_minimal = false;
            }
        }
    }

    // Cost accounting: granted minutes are paid at the resource's hourly
    // overtime rate, whether or not work ultimately fills them.
    let mut overtime: Vec<OvertimeResourceCost> = Vec::new();
    let mut total_overtime_minutes: i64 = 0;
    let mut total_overtime_cost = 0.0_f64;
    for ot in &resolved.overtime {
        let extensions: Vec<OvertimeExtension> = pairs
            .iter()
            .filter(|(r, _)| r == &ot.resource)
            .filter_map(|p| {
                let minutes = ext.get(p).copied().unwrap_or(0);
                (minutes > 0).then(|| OvertimeExtension {
                    resource: p.0.clone(),
                    production_date: p.1,
                    minutes,
                })
            })
            .collect();
        let minutes: i64 = extensions.iter().map(|e| e.minutes).sum();
        let hours = minutes as f64 / 60.0;
        let cost = hours * ot.overtime_cost_per_hour;
        if !cost.is_finite() {
            return Err(BobbinError::new(
                ErrorCode::ArithmeticOverflow,
                format!(
                    "overtime cost for '{}' overflows finite monetary range",
                    ot.resource
                ),
            )
            .resource(&ot.resource));
        }
        total_overtime_minutes = total_overtime_minutes.checked_add(minutes).ok_or_else(|| {
            BobbinError::new(
                ErrorCode::ArithmeticOverflow,
                "total overtime minutes overflow the supported range",
            )
        })?;
        total_overtime_cost += cost;
        if !total_overtime_cost.is_finite() {
            return Err(BobbinError::new(
                ErrorCode::ArithmeticOverflow,
                "total overtime cost overflows finite monetary range",
            ));
        }
        overtime.push(OvertimeResourceCost {
            resource: ot.resource.clone(),
            extensions,
            total_overtime_minutes: minutes,
            overtime_hours: hours,
            overtime_cost_per_hour: ot.overtime_cost_per_hour,
            overtime_cost: cost,
        });
    }

    let penalty_saved = baseline.total_late_penalty - current.total_late_penalty;
    let net_cost_delta = total_overtime_cost - penalty_saved;
    if !penalty_saved.is_finite() || !net_cost_delta.is_finite() {
        return Err(BobbinError::new(
            ErrorCode::ArithmeticOverflow,
            "overtime monetary summary overflows finite f64 range",
        ));
    }
    Ok(OvertimePlan {
        site: resolved.site_name.clone(),
        zone: resolved.zone_name.clone(),
        baseline,
        extended: current,
        overtime,
        total_overtime_minutes,
        total_overtime_cost,
        penalty_saved,
        net_cost_delta,
        verified_minimal,
    })
}
