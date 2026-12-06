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
            (Some(t), Some(d)) => Some(t as f64 / 3600.0 * d.late_penalty_per_hour),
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

/// Analyze overtime cost against late penalty for a resolved input.
///
/// The baseline is the unmodified schedule. When it is already on time (or no
/// resource declares an allowance), the extended plan equals the baseline at
/// zero overtime cost. Otherwise the search grants one minute at a time to
/// the (resource, production date) pair whose exact re-schedule most improves
/// total tardiness (ties: lower penalty, then pair order), stops when no
/// single minute improves the objective or tardiness reaches zero, removes
/// any minute that does not worsen the objective, and verifies that every
/// remaining granted minute is necessary.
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

    let mut ext: BTreeMap<(String, NaiveDate), i64> = BTreeMap::new();
    let mut current = baseline.clone();
    if current.total_tardiness_seconds > 0 && !pairs.is_empty() {
        // Greedy ascent: each iteration grants exactly one minute, so the
        // loop terminates after at most the summed per-day caps iterations.
        loop {
            let mut best: Option<(usize, OvertimeScenario)> = None;
            for (idx, pair) in pairs.iter().enumerate() {
                let granted = ext.get(pair).copied().unwrap_or(0);
                if granted >= caps[pair] {
                    continue;
                }
                let mut cand = ext.clone();
                cand.insert(pair.clone(), granted + 1);
                // An extension that makes the schedule infeasible (e.g. the
                // bottleneck moves to a middle operation) is not a candidate.
                let Ok(ev) = evaluate(resolved, &cand) else {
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
            let Some((idx, ev)) = best else { break };
            *ext.entry(pairs[idx].clone()).or_insert(0) += 1;
            current = ev;
            if current.total_tardiness_seconds == 0 {
                break;
            }
        }
        // Reduction pass: drop any granted minute whose removal does not
        // worsen the objective (a plateau the ascent stepped onto).
        loop {
            let mut changed = false;
            for pair in pairs.iter().rev() {
                let granted = ext.get(pair).copied().unwrap_or(0);
                if granted == 0 {
                    continue;
                }
                let mut cand = ext.clone();
                cand.insert(pair.clone(), granted - 1);
                if let Ok(ev) = evaluate(resolved, &cand) {
                    if !better(&current, &ev) {
                        ext = cand;
                        current = ev;
                        changed = true;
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
        if let Ok(ev) = evaluate(resolved, &cand) {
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
        total_overtime_minutes += minutes;
        total_overtime_cost += cost;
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
    Ok(OvertimePlan {
        site: resolved.site_name.clone(),
        zone: resolved.zone_name.clone(),
        baseline,
        extended: current,
        overtime,
        total_overtime_minutes,
        total_overtime_cost,
        penalty_saved,
        net_cost_delta: total_overtime_cost - penalty_saved,
        verified_minimal,
    })
}
