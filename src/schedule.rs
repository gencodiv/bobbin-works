//! Deterministic drum schedule, rope release, and downstream timeline.
//!
//! The drum is the capacity-constraint resource. Its schedule is exact to the
//! second over its available intervals (shift union minus downtime), so work
//! pauses across downtime and shift boundaries. The rope releases only the
//! units the drum can consume; the rest are deferred. Downstream resources follow the
//! drum with unit transfer and precedence.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Serialize;

use crate::capacity::{available_intervals, capacity};
use crate::error::{BobbinError, ErrorCode};
use crate::interval::{total_minutes, Interval};
use crate::model::Resolved;

/// Buffer-management priority colors (Theory of Constraints).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BufferColor {
    Green,
    Yellow,
    Red,
    Black,
}

impl BufferColor {
    pub fn as_str(self) -> &'static str {
        match self {
            BufferColor::Green => "green",
            BufferColor::Yellow => "yellow",
            BufferColor::Red => "red",
            BufferColor::Black => "black",
        }
    }
}

/// Color an order by the fraction of the time buffer it has consumed.
///
/// Under one third green, one third to two thirds yellow, over two thirds red,
/// past due black.
pub fn buffer_color(elapsed_minutes: i64, buffer_minutes: i64) -> BufferColor {
    if buffer_minutes <= 0 {
        return BufferColor::Black;
    }
    if elapsed_minutes > buffer_minutes {
        BufferColor::Black
    } else if (elapsed_minutes as i128) * 3 >= (buffer_minutes as i128) * 2 {
        BufferColor::Red
    } else if (elapsed_minutes as i128) * 3 >= buffer_minutes as i128 {
        BufferColor::Yellow
    } else {
        BufferColor::Green
    }
}

/// One scheduled operation on a resource. A drum operation may be split into
/// several segments by downtime or a shift boundary.
#[derive(Debug, Clone, Serialize)]
pub struct OperationRecord {
    pub product: String,
    pub unit: u64,
    pub segments: Vec<Interval>,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// True when the operation finishes past the resource's nominal shift end
    /// (downstream tail absorbed by slack capacity).
    #[serde(default, skip_serializing_if = "is_false")]
    pub tail: bool,
    /// Minutes of work the horizon could not place inside the calendar. Only
    /// set when `tail` is true.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub spillover_minutes: i64,
}

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero(v: &i64) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Serialize)]
pub struct ResourceTimeline {
    pub resource: String,
    pub operations: Vec<OperationRecord>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleasedBatch {
    pub product: String,
    pub quantity: u64,
    pub buffer_color: BufferColor,
    pub first_start: DateTime<Utc>,
    pub last_end: DateTime<Utc>,
    pub elapsed_minutes: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeferredBatch {
    pub product: String,
    pub quantity: u64,
    pub minutes: i64,
    /// `None` means there is no eligible future shift ("no future capacity").
    pub next_production_date: Option<NaiveDate>,
}

/// The complete schedule output.
#[derive(Debug, Clone, Serialize)]
pub struct ScheduleOutput {
    pub site: String,
    pub zone: String,
    pub production_dates: Vec<NaiveDate>,
    pub recurring: bool,
    pub shifts: Vec<crate::calendar::ShiftInstance>,
    pub capacity: Vec<crate::capacity::ResourceCapacity>,
    pub bottleneck: Option<String>,
    pub shortfall_minutes: i64,
    pub drum: ResourceTimeline,
    pub downstream: Vec<ResourceTimeline>,
    pub released: Vec<ReleasedBatch>,
    pub deferred: Vec<DeferredBatch>,
    pub buffer_minutes: i64,
}

/// Result of consuming minutes from a set of available intervals.
struct ConsumeResult {
    segments: Vec<Interval>,
    /// Working time placed, in exact seconds. Minute counters derive from
    /// this by aggregate truncation, so a partially consumed unit and its
    /// downstream tail always sum to the unit's full duration.
    scheduled_seconds: i64,
    next: DateTime<Utc>,
}

/// Schedule `minutes` of work starting at `start`, walking through sorted
/// available intervals. Returns run segments, the seconds actually scheduled,
/// and where the cursor ends. Segments may pause and resume. Callers defer an
/// incomplete drum unit whole or label a downstream tail.
///
/// Consumption is exact to the second: the input contract accepts
/// second-precision timestamps, so an available fragment's sub-minute
/// remainder is carried across a pause boundary instead of being stranded at
/// each one. Capacity sums the same exact instants, so a zero shortfall always
/// means the work fits. Minute counters truncate only at the aggregate.
fn consume(available: &[Interval], start: DateTime<Utc>, minutes: i64) -> ConsumeResult {
    let mut segments = Vec::new();
    let mut remaining_secs = minutes * 60;
    let mut cursor = start;
    for av in available {
        if av.end <= cursor {
            continue;
        }
        let seg_start = cursor.max(av.start);
        // Cap the segment by the interval's remaining width so the addition
        // never overflows the timestamp, however large `remaining_secs` is.
        let available_here = (av.end - seg_start).num_seconds();
        let take = remaining_secs.min(available_here);
        if take <= 0 {
            continue;
        }
        let seg_end = seg_start + Duration::seconds(take);
        segments.push(Interval {
            start: seg_start,
            end: seg_end,
        });
        remaining_secs -= take;
        cursor = seg_end;
        if remaining_secs <= 0 {
            break;
        }
    }
    ConsumeResult {
        segments,
        scheduled_seconds: minutes * 60 - remaining_secs,
        next: cursor,
    }
}

/// The drum (bottleneck) resource, or the first route step of the first product
/// when every resource has protective capacity.
fn drum_resource(resolved: &Resolved, bottleneck: &Option<String>) -> String {
    if let Some(b) = bottleneck {
        return b.clone();
    }
    // Market demand constrains: pace from the first operation of the first product.
    let first = &resolved.sequence[0];
    resolved.products[first].route[0].resource.clone()
}

/// Run the full schedule.
pub fn schedule(resolved: &Resolved) -> Result<ScheduleOutput, BobbinError> {
    let rows = capacity(resolved)?;
    let bottleneck = rows
        .iter()
        .find(|r| r.is_bottleneck)
        .map(|r| r.resource.clone());
    let shortfall_minutes = bottleneck
        .as_ref()
        .map(|b| {
            rows.iter()
                .find(|r| &r.resource == b)
                .map(|r| r.demand_minutes - r.available_minutes)
                .unwrap_or(0)
        })
        .unwrap_or(0);

    let drum = drum_resource(resolved, &bottleneck);

    // v1 timeline requires the drum to be the first operation of every product.
    for p in resolved.products.values() {
        if p.route[0].resource != drum {
            return Err(BobbinError::new(
                ErrorCode::UnsupportedTimeline,
                format!(
                    "the bottleneck '{}' is not the first operation of product '{}'; a bottleneck-in-middle timeline is out of v1 scope (ADR open question)",
                    drum, p.name
                ),
            ));
        }
    }

    let available = available_intervals(resolved);
    let drum_available = available.get(&drum).cloned().unwrap_or_default();

    let horizon_start = drum_available.first().map(|i| i.start).unwrap_or_else(|| {
        resolved
            .shift_instances
            .iter()
            .map(|s| s.start)
            .min()
            .unwrap()
    });

    // --- Drum schedule ---
    let mut cursor = horizon_start;
    let mut drum_ops: Vec<OperationRecord> = Vec::new();
    let mut released_units: Vec<(String, u64, DateTime<Utc>)> = Vec::new(); // (product, unit, finish)
    let mut deferred: BTreeMap<String, u64> = BTreeMap::new();

    'outer: for product in &resolved.sequence {
        let qty = *resolved.orders.get(product).unwrap_or(&0);
        let unit_min = resolved.products[product].route[0].minutes as i64;
        let mut scheduled_qty: u64 = 0;
        for unit in 1..=qty {
            let res = consume(&drum_available, cursor, unit_min);
            if res.scheduled_seconds == unit_min * 60 {
                let start = res.segments[0].start;
                let end = res.segments.last().unwrap().end;
                drum_ops.push(OperationRecord {
                    product: product.clone(),
                    unit,
                    segments: res.segments,
                    start,
                    end,
                    tail: false,
                    spillover_minutes: 0,
                });
                released_units.push((product.clone(), unit, end));
                cursor = res.next;
                scheduled_qty += 1;
            } else {
                // Unit is atomic: a partially schedulable unit is deferred whole.
                deferred.insert(product.clone(), qty - scheduled_qty);
                for later in resolved
                    .sequence
                    .iter()
                    .skip_while(|p| *p != product)
                    .skip(1)
                {
                    deferred.insert(later.clone(), *resolved.orders.get(later).unwrap_or(&0));
                }
                break 'outer;
            }
        }
    }

    // --- Downstream timeline (unit transfer, precedence) ---
    //
    // Each operation uses its resource's available intervals. Work beyond the
    // horizon is labeled as a tail.
    let mut downstream: BTreeMap<String, Vec<OperationRecord>> = BTreeMap::new();
    let mut cursors: BTreeMap<String, DateTime<Utc>> = BTreeMap::new();
    // The last actual shift end per resource. A tail must start no earlier
    // than this instant; declared downtime is contained inside shifts, so the
    // shift end also dominates every downtime end.
    let mut shift_end_by_resource: BTreeMap<String, DateTime<Utc>> = BTreeMap::new();
    for s in &resolved.shift_instances {
        for r in &s.resources {
            let entry = shift_end_by_resource.entry(r.clone()).or_insert(s.end);
            if s.end > *entry {
                *entry = s.end;
            }
        }
    }
    for r in &resolved.resources {
        if *r != drum {
            downstream.insert(r.clone(), Vec::new());
        }
    }
    for (product, unit, drum_finish) in &released_units {
        let mut prev_finish = *drum_finish;
        for step in resolved.products[product].route.iter().skip(1) {
            let avail = available
                .get(&step.resource)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            let start = cursors
                .get(&step.resource)
                .map(|c| (*c).max(prev_finish))
                .unwrap_or(prev_finish);
            let unit_min = step.minutes as i64;
            let mut res = consume(avail, start, unit_min);
            let tail = res.scheduled_seconds < unit_min * 60;
            let shift_end = shift_end_by_resource.get(&step.resource).copied();
            let spillover_minutes = if tail {
                // Exact remaining work; the consumed part plus the tail sum to
                // the unit's full duration even across a sub-minute boundary.
                let remaining_secs = unit_min * 60 - res.scheduled_seconds;
                let remaining = remaining_secs / 60;
                // A tail runs past the calendar: it starts at the resource's
                // actual shift end, after all declared downtime, and never
                // before the preceding operation finishes (`res.next` keeps
                // precedence). It must not land inside downtime.
                let mut tail_start = res.next;
                if let Some(se) = shift_end {
                    if tail_start < se {
                        tail_start = se;
                    }
                }
                let delta = Duration::try_seconds(remaining_secs).ok_or_else(|| {
                    BobbinError::new(
                        ErrorCode::ArithmeticOverflow,
                        format!(
                            "downstream work of {} minutes on '{}' exceeds the supported duration range",
                            remaining, step.resource
                        ),
                    )
                    .resource(&step.resource)
                })?;
                let tail_end = tail_start.checked_add_signed(delta).ok_or_else(|| {
                    BobbinError::new(
                        ErrorCode::ArithmeticOverflow,
                        format!(
                            "downstream tail on '{}' extends beyond the supported time range",
                            step.resource
                        ),
                    )
                    .resource(&step.resource)
                })?;
                res.segments.push(Interval {
                    start: tail_start,
                    end: tail_end,
                });
                res.next = tail_end;
                remaining
            } else {
                0
            };
            let op_start = res.segments.first().map(|s| s.start).unwrap_or(res.next);
            let op_end = res.next;
            downstream
                .get_mut(&step.resource)
                .expect("downstream resource initialized")
                .push(OperationRecord {
                    product: product.clone(),
                    unit: *unit,
                    segments: res.segments,
                    start: op_start,
                    end: op_end,
                    tail,
                    spillover_minutes,
                });
            cursors.insert(step.resource.clone(), op_end);
            prev_finish = op_end;
        }
    }

    // --- Scheduled minutes and actual utilization ---
    let mut scheduled_by_resource: BTreeMap<String, i64> = BTreeMap::new();
    for r in &resolved.resources {
        scheduled_by_resource.insert(r.clone(), 0);
    }
    for op in &drum_ops {
        *scheduled_by_resource.get_mut(&drum).unwrap() += total_minutes(&op.segments);
    }
    for (r, ops) in &downstream {
        let sum: i64 = ops.iter().map(|o| total_minutes(&o.segments)).sum();
        *scheduled_by_resource.get_mut(r).unwrap() += sum;
    }

    let mut rows = rows;
    for row in rows.iter_mut() {
        row.scheduled_minutes = *scheduled_by_resource.get(&row.resource).unwrap_or(&0);
        row.actual_utilization = if row.available_minutes > 0 {
            Some(row.scheduled_minutes as f64 / row.available_minutes as f64)
        } else {
            None
        };
    }

    // --- Buffer ---
    let drum_makespan = drum_ops
        .iter()
        .map(|o| o.end)
        .max()
        .and_then(|mx| {
            drum_ops
                .iter()
                .map(|o| o.start)
                .min()
                .map(|mn| (mx - mn).num_minutes())
        })
        .unwrap_or(0);
    let buffer_minutes = resolved
        .time_buffer_minutes
        .unwrap_or((drum_makespan / 2).max(1));

    // --- Released batches ---
    let mut released: Vec<ReleasedBatch> = Vec::new();
    for product in &resolved.sequence {
        let units: Vec<&OperationRecord> =
            drum_ops.iter().filter(|o| &o.product == product).collect();
        if units.is_empty() {
            continue;
        }
        let first_start = units.iter().map(|o| o.start).min().unwrap();
        let last_end = units.iter().map(|o| o.end).max().unwrap();
        let elapsed = (last_end - first_start).num_minutes();
        released.push(ReleasedBatch {
            product: product.clone(),
            quantity: units.len() as u64,
            buffer_color: buffer_color(elapsed, buffer_minutes),
            first_start,
            last_end,
            elapsed_minutes: elapsed,
        });
    }

    // --- Deferred batches ---
    let mut deferred_batches: Vec<DeferredBatch> = Vec::new();
    for product in &resolved.sequence {
        if let Some(qty) = deferred.get(product) {
            let unit_min = resolved.products[product].route[0].minutes as i64;
            let next_production_date = if resolved.recurring {
                resolved.last_production_date.succ_opt()
            } else {
                None
            };
            deferred_batches.push(DeferredBatch {
                product: product.clone(),
                quantity: *qty,
                minutes: (*qty as i64).checked_mul(unit_min).ok_or_else(|| {
                    BobbinError::new(
                        ErrorCode::ArithmeticOverflow,
                        format!(
                            "deferred minutes for '{}' overflow the supported range",
                            product
                        ),
                    )
                })?,
                next_production_date,
            });
        }
    }

    let downstream_timelines: Vec<ResourceTimeline> = downstream
        .into_iter()
        .map(|(r, ops)| ResourceTimeline {
            resource: r,
            operations: ops,
        })
        .collect();

    Ok(ScheduleOutput {
        site: resolved.site_name.clone(),
        zone: resolved.zone_name.clone(),
        production_dates: resolved
            .shift_instances
            .iter()
            .map(|s| s.production_date)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect(),
        recurring: resolved.recurring,
        shifts: resolved.shift_instances.clone(),
        capacity: rows,
        bottleneck,
        shortfall_minutes,
        drum: ResourceTimeline {
            resource: drum,
            operations: drum_ops,
        },
        downstream: downstream_timelines,
        released,
        deferred: deferred_batches,
        buffer_minutes,
    })
}
