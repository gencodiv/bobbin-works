//! Available time, load, utilization, and bottleneck detection.
//!
//! The bottleneck uses the Theory of Constraints definition verbatim: a
//! resource whose capacity is equal to or less than the demand placed on it.
//! Available time is the union of shift intervals minus downtime intervals;
//! load is the sum of demanded operation minutes.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::error::ShiftError;
use crate::interval::{difference, total_minutes, union, Interval};
use crate::model::Resolved;

/// Per-resource capacity picture. Demand-based utilization is the planning
/// ratio; actual utilization (filled in after scheduling) uses scheduled work.
#[derive(Debug, Clone, Serialize)]
pub struct ResourceCapacity {
    pub resource: String,
    pub available_minutes: i64,
    pub demand_minutes: i64,
    pub demand_utilization: f64,
    pub scheduled_minutes: i64,
    pub actual_utilization: f64,
    pub is_bottleneck: bool,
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
pub fn demand_minutes(resolved: &Resolved) -> BTreeMap<String, i64> {
    let mut map: BTreeMap<String, i64> = BTreeMap::new();
    for r in &resolved.resources {
        map.insert(r.clone(), 0);
    }
    for (product, qty) in &resolved.orders {
        if let Some(p) = resolved.products.get(product) {
            for step in &p.route {
                *map.get_mut(&step.resource).expect("route validated") +=
                    (*qty as i64) * (step.minutes as i64);
            }
        }
    }
    map
}

/// Compute capacity, utilization, and the bottleneck.
pub fn capacity(resolved: &Resolved) -> Result<Vec<ResourceCapacity>, ShiftError> {
    let available = available_intervals(resolved);
    let demand = demand_minutes(resolved);

    let mut rows = Vec::with_capacity(resolved.resources.len());
    for r in &resolved.resources {
        let avail = total_minutes(available.get(r).map(|v| v.as_slice()).unwrap_or(&[]));
        let load = *demand.get(r).unwrap_or(&0);
        let demand_utilization = if avail > 0 {
            load as f64 / avail as f64
        } else {
            // No available time: any positive demand is unbounded utilization.
            if load > 0 {
                f64::INFINITY
            } else {
                0.0
            }
        };
        rows.push(ResourceCapacity {
            resource: r.clone(),
            available_minutes: avail,
            demand_minutes: load,
            demand_utilization,
            scheduled_minutes: 0,
            actual_utilization: 0.0,
            is_bottleneck: false,
        });
    }

    // Bottleneck: the resource with the highest utilization whose load meets or
    // exceeds available time. Ties break on the larger queued load (excess
    // demand), then on name for determinism.
    let mut best: Option<usize> = None;
    for (i, row) in rows.iter().enumerate() {
        let is_ccr = row.demand_minutes >= row.available_minutes && row.available_minutes > 0;
        if !is_ccr {
            continue;
        }
        match best {
            None => best = Some(i),
            Some(b) => {
                let cur = &rows[b];
                if row.demand_utilization > cur.demand_utilization {
                    best = Some(i);
                } else if (row.demand_utilization - cur.demand_utilization).abs() < f64::EPSILON {
                    let cur_excess = cur.demand_minutes - cur.available_minutes;
                    let row_excess = row.demand_minutes - row.available_minutes;
                    if row_excess > cur_excess
                        || (row_excess == cur_excess && row.resource < cur.resource)
                    {
                        best = Some(i);
                    }
                }
            }
        }
    }

    let bottleneck = match best {
        Some(i) => {
            let b = &rows[i];
            Bottleneck {
                resource: Some(b.resource.clone()),
                shortfall_minutes: b.demand_minutes - b.available_minutes,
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
