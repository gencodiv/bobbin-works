//! Available time, load, utilization, and bottleneck detection.
//!
//! The bottleneck uses the Theory of Constraints definition verbatim: a
//! resource whose capacity is equal to or less than the demand placed on it.
//! Available time is the union of shift intervals minus downtime intervals;
//! load is the sum of demanded operation minutes.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::error::{BobbinError, ErrorCode};
use crate::interval::{difference, total_minutes, union, Interval};
use crate::model::Resolved;

/// Per-resource capacity picture. Demand-based utilization is the planning
/// ratio; actual utilization (filled in after scheduling) uses scheduled work.
/// Both ratios include setup (changeover) time, which is real demand on the
/// resource. Utilization is `None` when the resource has no available time
/// (division by zero is undefined rather than a number).
#[derive(Debug, Clone, Serialize)]
pub struct ResourceCapacity {
    pub resource: String,
    pub available_minutes: i64,
    /// Run demand: the sum of demanded operation minutes, without setup.
    pub demand_minutes: i64,
    /// Setup demand from the sequence's product transitions on this resource.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub setup_demand_minutes: i64,
    pub demand_utilization: Option<f64>,
    /// Scheduled run minutes, without setup.
    pub scheduled_minutes: i64,
    /// Scheduled setup minutes, reported separately from run minutes.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub scheduled_setup_minutes: i64,
    pub actual_utilization: Option<f64>,
    pub is_bottleneck: bool,
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

/// The identified bottleneck and its shortfall.
#[derive(Debug, Clone)]
pub struct Bottleneck {
    /// `None` when every resource has protective capacity.
    pub resource: Option<String>,
    pub shortfall_minutes: i64,
}

/// Compute the available intervals (shift union minus downtime) per resource.
pub fn available_intervals(resolved: &Resolved) -> BTreeMap<String, Vec<Interval>> {
    let mut map: BTreeMap<String, Vec<Interval>> = BTreeMap::new();
    for r in &resolved.resources {
        let shifts: Vec<Interval> = resolved
            .shift_instances
            .iter()
            .filter(|s| s.resources.iter().any(|x| x == r))
            .map(|s| s.interval())
            .collect();
        let shift_union = union(shifts);
        let downtime: Vec<Interval> = resolved
            .downtime
            .iter()
            .filter(|d| d.resource == *r)
            .map(|d| d.interval)
            .collect();
        map.insert(r.clone(), difference(&shift_union, &downtime));
    }
    map
}

/// Compute demand (load) per resource from routes and orders.
///
/// Accumulation rejects quantities that exceed the i64 minute counters, such as
/// 10^18 units at 20 minutes each.
pub fn demand_minutes(resolved: &Resolved) -> Result<BTreeMap<String, i64>, BobbinError> {
    let mut map: BTreeMap<String, i64> = BTreeMap::new();
    for r in &resolved.resources {
        map.insert(r.clone(), 0);
    }
    for (product, qty) in &resolved.orders {
        if let Some(p) = resolved.products.get(product) {
            for step in &p.route {
                let entry = map.get_mut(&step.resource).expect("route validated");
                let add = (*qty as u128) * (step.minutes as u128);
                let total = (*entry as u128) + add;
                if total > i64::MAX as u128 {
                    return Err(BobbinError::new(
                        ErrorCode::ArithmeticOverflow,
                        format!(
                            "demand for resource '{}' overflows the supported minute range",
                            step.resource
                        ),
                    )
                    .resource(&step.resource));
                }
                *entry = total as i64;
            }
        }
    }
    Ok(map)
}

/// Compute setup (changeover) demand per resource from the drum sequence.
///
/// A resource sees the ordered products whose routes visit it, in sequence
/// order; every adjacent pair is one transition consuming the matrix's setup
/// seconds. The first product on a resource needs no setup (nothing precedes
/// it). Seconds sum exactly and truncate to whole minutes only at the
/// aggregate, like every other minute counter.
pub fn setup_demand_minutes(resolved: &Resolved) -> Result<BTreeMap<String, i64>, BobbinError> {
    let mut map: BTreeMap<String, i64> = BTreeMap::new();
    for r in &resolved.resources {
        let mut total_secs: i128 = 0;
        let mut prev: Option<&str> = None;
        for product in &resolved.sequence {
            let visits = resolved.products[product]
                .route
                .iter()
                .any(|s| &s.resource == r);
            if !visits {
                continue;
            }
            if let Some(p) = prev {
                total_secs += i128::from(resolved.changeovers.setup_seconds(p, product));
                if total_secs > i64::MAX as i128 {
                    return Err(BobbinError::new(
                        ErrorCode::ArithmeticOverflow,
                        format!(
                            "setup demand for resource '{}' overflows the supported minute range",
                            r
                        ),
                    )
                    .resource(r));
                }
            }
            prev = Some(product);
        }
        map.insert(r.clone(), (total_secs / 60) as i64);
    }
    Ok(map)
}

/// Compare two bottleneck candidates by utilization, then queued load, then
/// name. Uses exact integer cross-multiplication so equal ratios tie regardless
/// of floating-point rounding. A resource with no available time and positive
/// demand has infinite utilization and outranks every finite utilization.
fn ccr_preferred(a: (&str, i64, i64), b: (&str, i64, i64)) -> bool {
    // (name, demand, available). Return true when `a` should outrank `b`.
    let (name_a, demand_a, avail_a) = a;
    let (name_b, demand_b, avail_b) = b;

    let a_infinite = avail_a <= 0 && demand_a > 0;
    let b_infinite = avail_b <= 0 && demand_b > 0;
    if a_infinite && !b_infinite {
        return true;
    }
    if b_infinite && !a_infinite {
        return false;
    }
    if !a_infinite && !b_infinite {
        // Compare demand_a / avail_a with demand_b / avail_b exactly.
        let lhs = demand_a as i128 * avail_b as i128;
        let rhs = demand_b as i128 * avail_a as i128;
        if lhs != rhs {
            return lhs > rhs;
        }
    }
    // Equal utilization (both infinite or equal finite ratio): larger excess.
    let excess_a = demand_a - avail_a;
    let excess_b = demand_b - avail_b;
    if excess_a != excess_b {
        return excess_a > excess_b;
    }
    name_a < name_b
}

/// Compute capacity, utilization, and the bottleneck.
pub fn capacity(resolved: &Resolved) -> Result<Vec<ResourceCapacity>, BobbinError> {
    let available = available_intervals(resolved);
    let demand = demand_minutes(resolved)?;
    let setup_demand = setup_demand_minutes(resolved)?;

    let mut rows = Vec::with_capacity(resolved.resources.len());
    for r in &resolved.resources {
        let avail = total_minutes(available.get(r).map(|v| v.as_slice()).unwrap_or(&[]));
        let load = *demand.get(r).unwrap_or(&0);
        let setup = *setup_demand.get(r).unwrap_or(&0);
        // Setup is real demand on the resource: the planning load is run plus
        // setup. The sum is checked, never wrapped.
        let total_load = load.checked_add(setup).ok_or_else(|| {
            BobbinError::new(
                ErrorCode::ArithmeticOverflow,
                format!(
                    "total demand for resource '{}' overflows the supported minute range",
                    r
                ),
            )
            .resource(r)
        })?;
        let demand_utilization = if avail > 0 {
            Some(total_load as f64 / avail as f64)
        } else {
            // No available time: utilization is undefined (not a number).
            None
        };
        rows.push(ResourceCapacity {
            resource: r.clone(),
            available_minutes: avail,
            demand_minutes: load,
            setup_demand_minutes: setup,
            demand_utilization,
            scheduled_minutes: 0,
            scheduled_setup_minutes: 0,
            actual_utilization: None,
            is_bottleneck: false,
        });
    }

    // Bottleneck: the resource with the highest demand utilization whose load
    // (run plus setup) meets or exceeds available time (a resource with
    // positive demand and no available time qualifies with infinite
    // utilization). Ties break on the larger queued load (excess demand),
    // then on name for determinism.
    let mut best: Option<usize> = None;
    for (i, row) in rows.iter().enumerate() {
        let load = row.demand_minutes + row.setup_demand_minutes;
        let is_ccr = load > 0 && load >= row.available_minutes;
        if !is_ccr {
            continue;
        }
        match best {
            None => best = Some(i),
            Some(b) => {
                let cur = &rows[b];
                let a = (row.resource.as_str(), load, row.available_minutes);
                let bval = (
                    cur.resource.as_str(),
                    cur.demand_minutes + cur.setup_demand_minutes,
                    cur.available_minutes,
                );
                if ccr_preferred(a, bval) {
                    best = Some(i);
                }
            }
        }
    }

    let bottleneck = match best {
        Some(i) => {
            let b = &rows[i];
            Bottleneck {
                resource: Some(b.resource.clone()),
                shortfall_minutes: b.demand_minutes + b.setup_demand_minutes - b.available_minutes,
            }
        }
        None => Bottleneck {
            resource: None,
            shortfall_minutes: 0,
        },
    };

    if let Some(name) = &bottleneck.resource {
        if let Some(row) = rows.iter_mut().find(|r| &r.resource == name) {
            row.is_bottleneck = true;
        }
    }

    Ok(rows)
}
