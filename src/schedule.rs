//! Deterministic drum schedule, rope release, and downstream timeline.
//!
//! The drum is the capacity-constraint resource. Its schedule is exact to the
//! second over its available intervals (shift union minus downtime), so work
//! pauses across downtime and shift boundaries. The rope releases only the
//! units the drum can consume; the rest are deferred. Downstream resources follow the
//! drum with unit transfer and precedence, or with progressive transfer
//! batches when an order declares `transfer_batch_size`.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Serialize;

use crate::capacity::{available_intervals, capacity, ceil_minutes, setup_demand_seconds};
use crate::error::{BobbinError, ErrorCode};
use crate::interval::{total_minutes, total_seconds, Interval};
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
/// several segments by downtime or a shift boundary. `unit` is the lowest
/// unit index in the operation; `units` is how many units it covers (a
/// progressive transfer batch moves as one operation). Unit transfer always
/// reports one unit per operation and omits the field.
#[derive(Debug, Clone, Serialize)]
pub struct OperationRecord {
    pub product: String,
    pub unit: u64,
    #[serde(default, skip_serializing_if = "is_one")]
    pub units: u64,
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
fn is_one(v: &u64) -> bool {
    *v == 1
}

/// One sequence-dependent setup consumed on a resource between two products.
/// Like a run operation, a setup may split into several segments across
/// downtime or a shift boundary. Setup minutes are reported separately from
/// run minutes and from downtime.
///
/// A downstream setup that cannot finish inside the resource's calendar
/// receives a labeled tail past the final shift end, exactly like a downstream
/// run tail. The exact seconds split into `in_shift_setup_seconds` (placed
/// inside available intervals) and `spillover_setup_seconds` (the tail). Only
/// the in-shift part counts toward `scheduled_setup_minutes` and actual
/// utilization; the spillover is reported, never silently counted as in-shift
/// work.
#[derive(Debug, Clone, Serialize)]
pub struct SetupRecord {
    pub from_product: String,
    pub to_product: String,
    pub segments: Vec<Interval>,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// Total working setup minutes, in-shift plus tail (aggregate truncation,
    /// like other counters).
    pub setup_minutes: i64,
    /// Exact setup seconds placed inside the resource's available intervals.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub in_shift_setup_seconds: i64,
    /// Exact setup seconds in the tail past the resource's final shift end.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub spillover_setup_seconds: i64,
    /// True when the setup finishes past the resource's nominal shift end
    /// (downstream tail absorbed by slack capacity).
    #[serde(default, skip_serializing_if = "is_false")]
    pub tail: bool,
    /// Minutes of setup the horizon could not place inside the calendar.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub spillover_minutes: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResourceTimeline {
    pub resource: String,
    pub operations: Vec<OperationRecord>,
    /// Setups consumed on this resource, in consumption order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setups: Vec<SetupRecord>,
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

/// Learning-curve ramp-up cost of one style, aggregated over every resource and
/// every scheduled unit of its route. `nominal_run_seconds` is the work content
/// (quantity × route minutes); `effective_run_seconds` is the time actually
/// consumed once each day's efficiency is applied; `ramp_loss_seconds` is the
/// difference — the true cost of running the style in short, ramped batches.
/// Only styles that declare a `learning_curve` appear here.
#[derive(Debug, Clone, Serialize)]
pub struct ProductRamp {
    pub product: String,
    pub nominal_run_seconds: i64,
    pub effective_run_seconds: i64,
    pub ramp_loss_seconds: i64,
}

/// Progressive-bundle flow of one style: how its units moved downstream.
///
/// A unit is **in work in process (WIP)** from the instant it leaves the drum
/// until its last route operation ends; the intervals are half-open, so a
/// unit that completes exactly when the next one is released is not counted
/// twice. `peak_wip_units` is the exact maximum of that count over the
/// horizon, and the lead time of a unit is `completion − release` (pauses
/// and waiting included).
#[derive(Debug, Clone, Serialize)]
pub struct ProductFlow {
    pub product: String,
    /// Declared batch size; `1` for a style transferred unit by unit.
    pub transfer_batch_size: u32,
    /// Units that left the drum (deferred units never enter the flow).
    pub units: u64,
    pub peak_wip_units: u64,
    /// Sum of every unit's lead time, exact seconds.
    pub total_lead_time_seconds: i64,
    /// `total_lead_time_seconds / units`; `0.0` when no unit was released.
    pub average_lead_time_seconds: f64,
}

/// Schedule summary of progressive-bundle flow. Present only when at least
/// one order declares `transfer_batch_size`, so unit-transfer schedules are
/// byte-identical to before.
#[derive(Debug, Clone, Serialize)]
pub struct FlowSummary {
    pub products: Vec<ProductFlow>,
    /// Peak over all styles of the number of units in WIP at one instant.
    pub peak_wip_units: u64,
    /// Mean lead time over every released unit of every style.
    pub average_lead_time_seconds: f64,
    /// First drum start to the last completion of any unit (drum end for a
    /// single-step route), exact seconds.
    pub makespan_seconds: i64,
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
    /// Learning-curve ramp-up cost per style; empty (and omitted from JSON)
    /// when no product declares a `learning_curve`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ramp: Vec<ProductRamp>,
    /// Progressive-bundle flow summary; omitted (and absent from JSON) when
    /// no order declares `transfer_batch_size`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<FlowSummary>,
}

/// Result of consuming minutes from a set of available intervals.
struct ConsumeResult {
    segments: Vec<Interval>,
    /// Work still to place, including the fraction of a minute after a pause.
    remaining_seconds: i128,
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
    consume_impl(available, start, i128::from(minutes) * 60)
}

/// Schedule an exact number of seconds (setup time) through the same engine.
fn consume_seconds(available: &[Interval], start: DateTime<Utc>, seconds: i64) -> ConsumeResult {
    consume_impl(available, start, i128::from(seconds))
}

fn consume_impl(
    available: &[Interval],
    start: DateTime<Utc>,
    mut remaining_secs: i128,
) -> ConsumeResult {
    let mut segments = Vec::new();
    let mut cursor = start;
    for av in available {
        if av.end <= cursor {
            continue;
        }
        let seg_start = cursor.max(av.start);
        // Cap the segment by the interval's remaining width so the addition
        // never overflows the timestamp, however large `remaining_secs` is.
        let available_here = (av.end - seg_start).num_seconds();
        let take = remaining_secs.min(i128::from(available_here)) as i64;
        if take <= 0 {
            continue;
        }
        let seg_end = seg_start + Duration::seconds(take);
        segments.push(Interval {
            start: seg_start,
            end: seg_end,
        });
        remaining_secs -= i128::from(take);
        cursor = seg_end;
        if remaining_secs <= 0 {
            break;
        }
    }
    ConsumeResult {
        segments,
        remaining_seconds: remaining_secs,
        next: cursor,
    }
}

/// Extend a partially consumed activity (run or setup) with a tail past the
/// calendar. The tail starts no earlier than the resource's final shift end,
/// after all declared downtime, and never before the activity's cursor
/// (`res.next` keeps precedence). Returns the spillover minutes, truncated at
/// the aggregate like every other minute counter.
fn place_tail(
    res: &mut ConsumeResult,
    shift_end: Option<DateTime<Utc>>,
    resource: &str,
) -> Result<i64, BobbinError> {
    let remaining_secs = res.remaining_seconds;
    let mut tail_start = res.next;
    if let Some(se) = shift_end {
        if tail_start < se {
            tail_start = se;
        }
    }
    let delta = i64::try_from(remaining_secs)
        .ok()
        .and_then(Duration::try_seconds)
        .ok_or_else(|| {
            BobbinError::new(
                ErrorCode::ArithmeticOverflow,
                format!(
                    "downstream work of {} minutes on '{}' exceeds the supported duration range",
                    remaining_secs / 60,
                    resource
                ),
            )
            .resource(resource)
        })?;
    let tail_end = tail_start.checked_add_signed(delta).ok_or_else(|| {
        BobbinError::new(
            ErrorCode::ArithmeticOverflow,
            format!(
                "downstream tail on '{}' extends beyond the supported time range",
                resource
            ),
        )
        .resource(resource)
    })?;
    res.segments.push(Interval {
        start: tail_start,
        end: tail_end,
    });
    res.next = tail_end;
    Ok(delta.num_minutes())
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

/// Per-resource learning-curve day counter. The ramp day is the number of
/// distinct production dates on which the resource has started a unit of the
/// current style, beginning at 1; it resets when the resource switches to a
/// different style. Dates are attributed by shift production date (a night
/// shift belongs to its start date), so a unit that pauses overnight keeps the
/// day of the shift it started in.
#[derive(Debug, Default)]
struct RampTracker {
    current_product: Option<String>,
    day: usize,
    last_date: Option<NaiveDate>,
}

impl RampTracker {
    fn day_for(&mut self, product: &str, date: NaiveDate) -> usize {
        match self.current_product.as_deref() {
            Some(p) if p == product => {
                if self.last_date != Some(date) {
                    self.day += 1;
                    self.last_date = Some(date);
                }
            }
            _ => {
                self.current_product = Some(product.to_owned());
                self.day = 1;
                self.last_date = Some(date);
            }
        }
        self.day
    }
}

/// The instant at which work starting from `cursor` actually begins: the first
/// available interval that has not ended, clamped to its start. `None` when no
/// available time remains.
fn next_start(available: &[Interval], cursor: DateTime<Utc>) -> Option<DateTime<Utc>> {
    available
        .iter()
        .find(|av| av.end > cursor)
        .map(|av| cursor.max(av.start))
}

/// The production date owning an instant on a resource: the earliest production
/// date among the resource's shift instances that contain it. Falls back to the
/// site-zone calendar date when no shift contains it (a tail past the horizon).
fn production_date_of(resolved: &Resolved, resource: &str, t: DateTime<Utc>) -> NaiveDate {
    let mut best: Option<NaiveDate> = None;
    for s in &resolved.shift_instances {
        if s.resources.iter().any(|r| r == resource)
            && s.start <= t
            && t < s.end
            && best.is_none_or(|d| s.production_date < d)
        {
            best = Some(s.production_date);
        }
    }
    best.unwrap_or_else(|| t.with_timezone(&resolved.zone).date_naive())
}

/// Effective unit seconds on ramp day `day`: `ceil(base_seconds / efficiency)`
/// computed as an exact integer ceiling over the micro-unit efficiency. The
/// last profile entry persists for days beyond the profile length. Overflow of
/// the supported duration range is rejected, never wrapped.
fn ramp_unit_seconds(
    unit_min: i64,
    profile: &[i64],
    day: usize,
    product: &str,
) -> Result<i64, BobbinError> {
    let base = i128::from(unit_min) * 60;
    let micro = profile[day.min(profile.len()) - 1];
    let scale = i128::from(crate::model::EFFICIENCY_SCALE);
    let eff = (base * scale + i128::from(micro) - 1) / i128::from(micro);
    i64::try_from(eff).map_err(|_| {
        BobbinError::new(
            ErrorCode::ArithmeticOverflow,
            format!(
                "ramp-up unit time for '{}' exceeds the supported duration range",
                product
            ),
        )
    })
}

/// One released unit's WIP interval: (drum finish, final completion).
type WipInterval = (DateTime<Utc>, DateTime<Utc>);

/// Exact peak count of half-open WIP intervals `[release, completion)` over
/// the timeline. Events at one instant process completions before releases,
/// so a unit completing exactly when another is released is never counted
/// twice; zero-width intervals contribute nothing.
fn peak_wip(events: &[WipInterval]) -> u64 {
    let mut deltas: Vec<(DateTime<Utc>, i64)> = Vec::with_capacity(events.len() * 2);
    for &(release, completion) in events {
        if release < completion {
            deltas.push((release, 1));
            deltas.push((completion, -1));
        }
    }
    deltas.sort();
    let mut count: i64 = 0;
    let mut peak: i64 = 0;
    for (_, delta) in deltas {
        count += delta;
        peak = peak.max(count);
    }
    peak as u64
}

/// Progressive-bundle flow summary over every released unit. Only called when
/// at least one order declares `transfer_batch_size`, so unit-transfer
/// schedules never carry a `flow` block.
fn flow_summary(
    resolved: &Resolved,
    drum_ops: &[OperationRecord],
    events: &BTreeMap<String, Vec<WipInterval>>,
) -> Result<FlowSummary, BobbinError> {
    let overflow = |product: &str| {
        BobbinError::new(
            ErrorCode::ArithmeticOverflow,
            format!(
                "lead-time total for '{}' overflows the supported range",
                product
            ),
        )
    };
    let mut products: Vec<ProductFlow> = Vec::new();
    let mut all: Vec<WipInterval> = Vec::new();
    let mut grand_total: i128 = 0;
    let mut grand_units: u64 = 0;
    for product in &resolved.sequence {
        let ev = events.get(product).map(|v| v.as_slice()).unwrap_or(&[]);
        let units = ev.len() as u64;
        let total: i128 = ev
            .iter()
            .map(|&(r, c)| i128::from((c - r).num_seconds()))
            .sum();
        let total = i64::try_from(total).map_err(|_| overflow(product))?;
        products.push(ProductFlow {
            product: product.clone(),
            transfer_batch_size: resolved.transfer_batches.get(product).copied().unwrap_or(1),
            units,
            peak_wip_units: peak_wip(ev),
            total_lead_time_seconds: total,
            average_lead_time_seconds: if units > 0 {
                total as f64 / units as f64
            } else {
                0.0
            },
        });
        all.extend_from_slice(ev);
        grand_total += i128::from(total);
        grand_units += units;
    }
    let grand_total = i64::try_from(grand_total).map_err(|_| overflow("all styles"))?;
    let makespan_seconds = match (
        drum_ops.iter().map(|o| o.start).min(),
        all.iter().map(|&(_, c)| c).max(),
    ) {
        (Some(start), Some(end)) => (end - start).num_seconds(),
        _ => 0,
    };
    Ok(FlowSummary {
        products,
        peak_wip_units: peak_wip(&all),
        average_lead_time_seconds: if grand_units > 0 {
            grand_total as f64 / grand_units as f64
        } else {
            0.0
        },
        makespan_seconds,
    })
}

/// Run the full schedule.
pub fn schedule(resolved: &Resolved) -> Result<ScheduleOutput, BobbinError> {
    let rows = capacity(resolved)?;
    let available = available_intervals(resolved);
    let setup_demand_secs = setup_demand_seconds(resolved)?;
    let bottleneck = rows
        .iter()
        .find(|r| r.is_bottleneck)
        .map(|r| r.resource.clone());
    // Shortfall derives from exact second totals, like bottleneck selection;
    // the reported minutes round up so a sub-minute deficit is never zero.
    let shortfall_minutes = bottleneck
        .as_ref()
        .map(|b| {
            rows.iter()
                .find(|r| &r.resource == b)
                .map(|r| {
                    let avail_secs =
                        total_seconds(available.get(b).map(|v| v.as_slice()).unwrap_or(&[]));
                    let load_secs = i128::from(r.demand_minutes) * 60
                        + i128::from(*setup_demand_secs.get(b).unwrap_or(&0));
                    ceil_minutes(load_secs - i128::from(avail_secs))
                })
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
    let mut drum_setups: Vec<SetupRecord> = Vec::new();
    let mut released_units: Vec<(String, u64, DateTime<Utc>)> = Vec::new(); // (product, unit, finish)
    let mut deferred: BTreeMap<String, u64> = BTreeMap::new();
    let mut last_drum_product: Option<String> = None;
    let mut drum_tracker = RampTracker::default();
    // product -> (nominal run seconds, effective run seconds) over scheduled units.
    let mut ramp_acc: BTreeMap<String, (i128, i128)> = BTreeMap::new();

    // Defer the current product's remaining quantity and every later product.
    let defer_from = |deferred: &mut BTreeMap<String, u64>, product: &str, remaining: u64| {
        deferred.insert(product.to_owned(), remaining);
        for later in resolved
            .sequence
            .iter()
            .skip_while(|p| *p != product)
            .skip(1)
        {
            deferred.insert(later.clone(), *resolved.orders.get(later).unwrap_or(&0));
        }
    };

    'outer: for product in &resolved.sequence {
        let qty = *resolved.orders.get(product).unwrap_or(&0);
        let unit_min = resolved.products[product].route[0].minutes as i64;

        // A product transition consumes its setup before the new product's
        // first unit. The first product on the drum needs no setup.
        if let Some(prev) = &last_drum_product {
            let setup_secs = resolved.changeovers.setup_seconds(prev, product);
            if setup_secs > 0 {
                let res = consume_seconds(&drum_available, cursor, setup_secs);
                if res.remaining_seconds > 0 {
                    // Setup is a precondition of the run: an incomplete setup
                    // defers the whole product and everything after it.
                    defer_from(&mut deferred, product, qty);
                    break 'outer;
                }
                let start = res.segments[0].start;
                let end = res.segments.last().unwrap().end;
                let in_shift_setup_seconds = total_seconds(&res.segments);
                drum_setups.push(SetupRecord {
                    from_product: prev.clone(),
                    to_product: product.clone(),
                    setup_minutes: total_minutes(&res.segments),
                    segments: res.segments,
                    start,
                    end,
                    in_shift_setup_seconds,
                    spillover_setup_seconds: 0,
                    tail: false,
                    spillover_minutes: 0,
                });
                cursor = res.next;
            }
        }

        let curve = resolved.learning_curves.get(product).map(|v| v.as_slice());
        let mut scheduled_qty: u64 = 0;
        for unit in 1..=qty {
            // Without a learning curve the nominal consume path is unchanged,
            // so an input without curves stays byte-identical. With a curve the
            // unit consumes its exact ramped seconds for the day it starts in.
            let res = match curve {
                None => consume(&drum_available, cursor, unit_min),
                Some(profile) => {
                    let Some(start_inst) = next_start(&drum_available, cursor) else {
                        defer_from(&mut deferred, product, qty - scheduled_qty);
                        break 'outer;
                    };
                    let date = production_date_of(resolved, &drum, start_inst);
                    let day = drum_tracker.day_for(product, date);
                    let eff = ramp_unit_seconds(unit_min, profile, day, product)?;
                    consume_seconds(&drum_available, cursor, eff)
                }
            };
            if res.remaining_seconds == 0 {
                let start = res.segments[0].start;
                let end = res.segments.last().unwrap().end;
                if curve.is_some() {
                    let entry = ramp_acc.entry(product.clone()).or_insert((0, 0));
                    entry.0 += i128::from(unit_min) * 60;
                    entry.1 += i128::from(total_seconds(&res.segments));
                }
                drum_ops.push(OperationRecord {
                    product: product.clone(),
                    unit,
                    units: 1,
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
                defer_from(&mut deferred, product, qty - scheduled_qty);
                break 'outer;
            }
        }
        last_drum_product = Some(product.clone());
    }

    // --- Transfer groups ---
    //
    // A transfer group is the set of units that moves downstream as one
    // operation: `transfer_batch_size` consecutive units of a style, or a
    // single unit when the style transfers unit by unit (the legacy path).
    // The final group of a style carries the remainder and may be shorter
    // than the declared batch. Groups keep drum release order, so downstream
    // precedence and resource serialization are unchanged.
    struct TransferGroup {
        product: String,
        first_unit: u64,
        units: u64,
        /// Drum finish of the group's last unit: the earliest instant the
        /// group can start its second route step.
        upstream_finish: DateTime<Utc>,
        /// Drum finish of every unit in the group, in unit order. A unit
        /// enters WIP at its own drum finish, not at the group's transfer.
        releases: Vec<DateTime<Utc>>,
    }
    let mut groups: Vec<TransferGroup> = Vec::new();
    {
        let mut i = 0;
        while i < released_units.len() {
            let product = released_units[i].0.clone();
            let batch = resolved
                .transfer_batches
                .get(&product)
                .copied()
                .unwrap_or(1) as usize;
            let mut j = i + 1;
            while j < released_units.len() && j - i < batch && released_units[j].0 == product {
                j += 1;
            }
            groups.push(TransferGroup {
                first_unit: released_units[i].1,
                units: (j - i) as u64,
                upstream_finish: released_units[j - 1].2,
                releases: released_units[i..j].iter().map(|r| r.2).collect(),
                product,
            });
            i = j;
        }
    }

    // --- Downstream timeline (unit / bundle transfer, precedence) ---
    //
    // Each operation uses its resource's available intervals. Work beyond the
    // horizon is labeled as a tail. A resource that switches products consumes
    // its setup first, through the same interval engine.
    let mut downstream: BTreeMap<String, Vec<OperationRecord>> = BTreeMap::new();
    let mut downstream_setups: BTreeMap<String, Vec<SetupRecord>> = BTreeMap::new();
    let mut cursors: BTreeMap<String, DateTime<Utc>> = BTreeMap::new();
    let mut last_product_by_resource: BTreeMap<String, String> = BTreeMap::new();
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
    let mut downstream_trackers: BTreeMap<String, RampTracker> = BTreeMap::new();
    for r in &resolved.resources {
        if *r != drum {
            downstream.insert(r.clone(), Vec::new());
            downstream_setups.insert(r.clone(), Vec::new());
            downstream_trackers.insert(r.clone(), RampTracker::default());
        }
    }
    // Per-style WIP events: (drum finish, final completion) of every released
    // unit. A single-step route completes at the drum, a zero-width interval.
    let mut flow_events: BTreeMap<String, Vec<WipInterval>> = BTreeMap::new();
    for group in &groups {
        let product = &group.product;
        let mut prev_finish = group.upstream_finish;
        for step in resolved.products[product].route.iter().skip(1) {
            let avail = available
                .get(&step.resource)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            let shift_end = shift_end_by_resource.get(&step.resource).copied();
            let mut start = cursors
                .get(&step.resource)
                .map(|c| (*c).max(prev_finish))
                .unwrap_or(prev_finish);

            // Setup when this resource switches from another product. The
            // first product on the resource needs no setup.
            if let Some(prev) = last_product_by_resource.get(&step.resource) {
                if prev != product {
                    let setup_secs = resolved.changeovers.setup_seconds(prev, product);
                    if setup_secs > 0 {
                        let mut sres = consume_seconds(avail, start, setup_secs);
                        let setup_tail = sres.remaining_seconds > 0;
                        // Seconds placed inside the calendar, captured before
                        // the tail is appended: only this part is in-shift
                        // work for utilization accounting.
                        let in_shift_setup_seconds = total_seconds(&sres.segments);
                        let setup_spillover = if setup_tail {
                            place_tail(&mut sres, shift_end, &step.resource)?
                        } else {
                            0
                        };
                        let spillover_setup_seconds =
                            total_seconds(&sres.segments) - in_shift_setup_seconds;
                        let setup_start =
                            sres.segments.first().map(|s| s.start).unwrap_or(sres.next);
                        let setup_end = sres.next;
                        downstream_setups
                            .get_mut(&step.resource)
                            .expect("downstream resource initialized")
                            .push(SetupRecord {
                                from_product: prev.clone(),
                                to_product: product.clone(),
                                setup_minutes: total_minutes(&sres.segments),
                                segments: sres.segments,
                                start: setup_start,
                                end: setup_end,
                                in_shift_setup_seconds,
                                spillover_setup_seconds,
                                tail: setup_tail,
                                spillover_minutes: setup_spillover,
                            });
                        start = setup_end;
                    }
                }
            }

            let unit_min = step.minutes as i64;
            let curve = resolved.learning_curves.get(product).map(|v| v.as_slice());
            let mut res = if group.units == 1 {
                // Unit transfer: the unchanged legacy consume path.
                match curve {
                    None => consume(avail, start, unit_min),
                    Some(profile) => {
                        let start_inst =
                            next_start(avail, start).unwrap_or_else(|| match shift_end {
                                Some(se) if se > start => se,
                                _ => start,
                            });
                        let date = production_date_of(resolved, &step.resource, start_inst);
                        let day = downstream_trackers
                            .get_mut(&step.resource)
                            .expect("downstream tracker initialized")
                            .day_for(product, date);
                        let eff = ramp_unit_seconds(unit_min, profile, day, product)?;
                        consume_seconds(avail, start, eff)
                    }
                }
            } else {
                // Progressive bundle: the whole batch is one operation. Every
                // unit of the batch consumes the ramp day of the batch's start
                // instant (they share one operation, hence one start day).
                let per_unit_secs: i128 = match curve {
                    None => i128::from(unit_min) * 60,
                    Some(profile) => {
                        let start_inst =
                            next_start(avail, start).unwrap_or_else(|| match shift_end {
                                Some(se) if se > start => se,
                                _ => start,
                            });
                        let date = production_date_of(resolved, &step.resource, start_inst);
                        let day = downstream_trackers
                            .get_mut(&step.resource)
                            .expect("downstream tracker initialized")
                            .day_for(product, date);
                        i128::from(ramp_unit_seconds(unit_min, profile, day, product)?)
                    }
                };
                let batch_secs = i64::try_from(per_unit_secs * i128::from(group.units))
                    .map_err(|_| {
                        BobbinError::new(
                            ErrorCode::ArithmeticOverflow,
                            format!(
                                "transfer-batch run time for '{}' on '{}' exceeds the supported duration range",
                                product, step.resource
                            ),
                        )
                        .resource(&step.resource)
                    })?;
                consume_seconds(avail, start, batch_secs)
            };
            let tail = res.remaining_seconds > 0;
            let spillover_minutes = if tail {
                // Exact remaining work; the consumed part plus the tail sum to
                // the batch's full duration even across a sub-minute boundary.
                place_tail(&mut res, shift_end, &step.resource)?
            } else {
                0
            };
            if curve.is_some() {
                let entry = ramp_acc.entry(product.clone()).or_insert((0, 0));
                entry.0 += i128::from(unit_min) * 60 * i128::from(group.units);
                entry.1 += i128::from(total_seconds(&res.segments));
            }
            let op_start = res.segments.first().map(|s| s.start).unwrap_or(res.next);
            let op_end = res.next;
            downstream
                .get_mut(&step.resource)
                .expect("downstream resource initialized")
                .push(OperationRecord {
                    product: product.clone(),
                    unit: group.first_unit,
                    units: group.units,
                    segments: res.segments,
                    start: op_start,
                    end: op_end,
                    tail,
                    spillover_minutes,
                });
            cursors.insert(step.resource.clone(), op_end);
            last_product_by_resource.insert(step.resource.clone(), product.clone());
            prev_finish = op_end;
        }
        // Every unit of the group completes at the group's final operation
        // end; on a single-step route each unit completes as it leaves the
        // drum (zero-width WIP interval and zero lead time).
        let entry = flow_events.entry(product.clone()).or_default();
        if resolved.products[product].route.len() == 1 {
            for &release in &group.releases {
                entry.push((release, release));
            }
        } else {
            for &release in &group.releases {
                entry.push((release, prev_finish));
            }
        }
    }

    // --- Scheduled minutes and actual utilization ---
    //
    // Accounting sums raw seconds per resource across all operations and
    // changeovers, then converts to minutes once at the aggregate (matching
    // capacity.rs). Run time counts all working segments, including labeled
    // downstream tails (ADR-001). Setup counts only the seconds placed inside
    // the calendar: post-shift setup spillover is reported separately and
    // never inflates in-shift utilization.
    let mut scheduled_by_resource: BTreeMap<String, i64> = BTreeMap::new();
    let mut scheduled_setup_by_resource: BTreeMap<String, i64> = BTreeMap::new();
    for r in &resolved.resources {
        scheduled_by_resource.insert(r.clone(), 0);
        scheduled_setup_by_resource.insert(r.clone(), 0);
    }
    for op in &drum_ops {
        *scheduled_by_resource.get_mut(&drum).unwrap() += total_seconds(&op.segments);
    }
    for s in &drum_setups {
        *scheduled_setup_by_resource.get_mut(&drum).unwrap() += s.in_shift_setup_seconds;
    }
    for (r, ops) in &downstream {
        let sum: i64 = ops.iter().map(|o| total_seconds(&o.segments)).sum();
        *scheduled_by_resource.get_mut(r).unwrap() += sum;
    }
    for (r, setups) in &downstream_setups {
        let sum: i64 = setups.iter().map(|s| s.in_shift_setup_seconds).sum();
        *scheduled_setup_by_resource.get_mut(r).unwrap() += sum;
    }

    let mut rows = rows;
    for row in rows.iter_mut() {
        let scheduled_secs = *scheduled_by_resource.get(&row.resource).unwrap_or(&0);
        let scheduled_setup_secs = *scheduled_setup_by_resource.get(&row.resource).unwrap_or(&0);
        row.scheduled_minutes = scheduled_secs / 60;
        row.scheduled_setup_minutes = scheduled_setup_secs / 60;
        let avail_secs = total_seconds(
            available
                .get(&row.resource)
                .map(|v| v.as_slice())
                .unwrap_or(&[]),
        );
        row.actual_utilization = if avail_secs > 0 {
            Some((scheduled_secs + scheduled_setup_secs) as f64 / avail_secs as f64)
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
        .map(|(r, ops)| {
            let setups = downstream_setups.remove(&r).unwrap_or_default();
            ResourceTimeline {
                resource: r,
                operations: ops,
                setups,
            }
        })
        .collect();

    // --- Learning-curve ramp report ---
    // One entry per style that declares a curve, in drum sequence order. A
    // style whose units were all deferred reports zero run time and zero loss.
    let mut ramp: Vec<ProductRamp> = Vec::new();
    for product in &resolved.sequence {
        if !resolved.learning_curves.contains_key(product) {
            continue;
        }
        let (nominal, effective) = ramp_acc.get(product).copied().unwrap_or((0, 0));
        let nominal = i64::try_from(nominal).map_err(|_| {
            BobbinError::new(
                ErrorCode::ArithmeticOverflow,
                format!(
                    "ramp run time for '{}' overflows the supported range",
                    product
                ),
            )
        })?;
        let effective = i64::try_from(effective).map_err(|_| {
            BobbinError::new(
                ErrorCode::ArithmeticOverflow,
                format!(
                    "ramp run time for '{}' overflows the supported range",
                    product
                ),
            )
        })?;
        ramp.push(ProductRamp {
            product: product.clone(),
            nominal_run_seconds: nominal,
            effective_run_seconds: effective,
            ramp_loss_seconds: effective - nominal,
        });
    }

    // --- Progressive-bundle flow summary ---
    // Present only when at least one order declares a transfer batch, so a
    // unit-transfer schedule serializes byte-identically to before.
    let flow = if resolved.transfer_batches.is_empty() {
        None
    } else {
        Some(flow_summary(resolved, &drum_ops, &flow_events)?)
    };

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
            setups: drum_setups,
        },
        downstream: downstream_timelines,
        released,
        deferred: deferred_batches,
        buffer_minutes,
        ramp,
        flow,
    })
}
