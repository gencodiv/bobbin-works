//! Input model and resolution into a trusted internal representation.
//!
//! Validation lives at the boundary: `resolve` turns raw JSON input into a
//! `Resolved` value in which types are trusted and logic is pure.

use std::collections::BTreeMap;

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use crate::calendar::{materialize, ShiftInstance, ShiftPattern};
use crate::error::{BobbinError, ErrorCode};
use crate::interval::Interval;
use crate::zone::{resolve_required, Fold};

/// A planned or unplanned stop category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DowntimeCategory {
    Planned,
    Unplanned,
}

impl DowntimeCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            DowntimeCategory::Planned => "planned",
            DowntimeCategory::Unplanned => "unplanned",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteInput {
    pub name: String,
    pub zone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShiftPatternInput {
    pub name: String,
    /// Local wall-clock start, `HH:MM` or `HH:MM:SS`.
    pub start: String,
    /// Local wall-clock end, `HH:MM` or `HH:MM:SS`.
    pub end: String,
    #[serde(default)]
    pub resources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DowntimeInput {
    pub resource: String,
    /// Local wall-clock start in the site zone, `YYYY-MM-DDTHH:MM:SS`.
    pub start: String,
    /// Local wall-clock end in the site zone, `YYYY-MM-DDTHH:MM:SS`.
    pub end: String,
    pub reason: String,
    pub category: DowntimeCategory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReasonCodeInput {
    pub code: String,
    pub category: DowntimeCategory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteStep {
    pub resource: String,
    pub minutes: u64,
}

/// Optional per-style learning-curve ramp-up. `daily_efficiency[d - 1]` is the
/// efficiency on the `d`-th production day of running the style on a resource
/// (the counter resets when the resource switches to a different style); the
/// last entry persists for every later day. Each value must lie in `(0, 1]`.
/// Absent from a product, its units run at the nominal route time exactly as
/// before.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearningCurveInput {
    pub daily_efficiency: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Product {
    pub name: String,
    pub route: Vec<RouteStep>,
    /// Optional style learning-curve ramp-up profile.
    #[serde(default)]
    pub learning_curve: Option<LearningCurveInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    pub product: String,
    pub quantity: u64,
    /// Optional progressive-bundle size: downstream operations start as soon
    /// as a complete batch of this many units leaves the upstream station.
    /// Must be `>= 1` and `<= quantity`. Absent, units transfer one at a time
    /// exactly as before.
    #[serde(default)]
    pub transfer_batch_size: Option<u32>,
    /// Optional due instant, local wall-clock `YYYY-MM-DDTHH:MM:SS` in the
    /// site zone. Only the `overtime` analyzer reads it.
    #[serde(default)]
    pub due_at: Option<String>,
    /// Optional late penalty per hour of tardiness, for the `overtime`
    /// analyzer. Requires `due_at`; must be finite and non-negative.
    #[serde(default)]
    pub late_penalty_per_hour: Option<f64>,
}

/// Per-resource overtime allowance for the `overtime` analyzer: how far the
/// resource's last shift on a production date may be extended, and what an
/// hour of that extension costs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OvertimeResourceInput {
    pub resource: String,
    /// Maximum extension minutes per production date; non-negative.
    pub max_overtime_minutes_per_day: i64,
    /// Cost of one hour of overtime; finite and non-negative.
    pub overtime_cost_per_hour: f64,
}

/// Optional overtime configuration consumed by `bobbin-works overtime`. It is
/// ignored by `schedule`, `capacity`, and `validate`, so an input that adds it
/// schedules exactly as before.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OvertimeInput {
    #[serde(default)]
    pub resources: Vec<OvertimeResourceInput>,
}

/// One sequence-dependent changeover definition: switching a resource from
/// `from_product` to `to_product` consumes `setup_minutes` of setup time
/// before the new product's run starts.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeoverEntry {
    /// Product (style) the resource switches from. `from_style` is an alias.
    #[serde(alias = "from_style")]
    pub from_product: String,
    /// Product (style) the resource switches to. `to_style` is an alias.
    #[serde(alias = "to_style")]
    pub to_product: String,
    /// Setup time in minutes. Fractional minutes are quantized to whole
    /// seconds at the boundary; the value must be finite and non-negative.
    pub setup_minutes: f64,
}

/// The optional sequence-dependent changeover matrix. Absent from an input,
/// no setup is ever consumed and the schedule behaves exactly as before.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeoverInput {
    #[serde(default)]
    pub entries: Vec<ChangeoverEntry>,
    /// Setup minutes for transitions without an explicit entry. When absent,
    /// unlisted transitions consume no setup.
    #[serde(default)]
    pub default_changeover_minutes: Option<f64>,
    /// When true (the default), entries referencing unknown products are
    /// rejected; when false, they are ignored so a shared matrix can cover
    /// more products than one input orders.
    #[serde(default = "default_true")]
    pub strict: bool,
}

/// The full schedule input, in JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleInput {
    pub site: SiteInput,
    pub production_dates: Vec<NaiveDate>,
    pub shifts: Vec<ShiftPatternInput>,
    pub resources: Vec<String>,
    #[serde(default)]
    pub downtime: Vec<DowntimeInput>,
    #[serde(default)]
    pub reason_codes: Vec<ReasonCodeInput>,
    pub products: Vec<Product>,
    pub orders: Vec<Order>,
    /// Explicit drum sequence of product names; defaults to order of first appearance.
    #[serde(default)]
    pub sequence: Vec<String>,
    /// Optional time-buffer minutes; defaults to half the drum makespan.
    #[serde(default)]
    pub time_buffer_minutes: Option<i64>,
    /// When true, deferred work targets the next production date after the
    /// horizon. When false, deferred work has no eligible future shift.
    #[serde(default = "default_true")]
    pub recurring: bool,
    /// Optional sequence-dependent changeover (setup) matrix.
    #[serde(default)]
    pub changeovers: Option<ChangeoverInput>,
    /// Optional per-resource overtime allowance for the `overtime` analyzer.
    #[serde(default)]
    pub overtime: Option<OvertimeInput>,
}

fn default_true() -> bool {
    true
}

/// A downtime event resolved to UTC instants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDowntime {
    pub resource: String,
    pub interval: Interval,
    pub reason: String,
    pub category: DowntimeCategory,
}

/// The trusted changeover lookup produced by [`resolve`]: exact setup seconds
/// per product transition, with an optional default for unlisted transitions.
#[derive(Debug, Clone, Default)]
pub struct ResolvedChangeovers {
    entries: BTreeMap<(String, String), i64>,
    default_seconds: Option<i64>,
}

impl ResolvedChangeovers {
    /// Setup seconds consumed when a resource switches from `from` to `to`.
    /// An explicit entry wins over the default; an unlisted transition with
    /// no default consumes nothing.
    pub fn setup_seconds(&self, from: &str, to: &str) -> i64 {
        self.entries
            .get(&(from.to_owned(), to.to_owned()))
            .copied()
            .or(self.default_seconds)
            .unwrap_or(0)
    }
}

/// A validated per-resource overtime allowance.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedOvertime {
    pub resource: String,
    pub max_overtime_minutes_per_day: i64,
    pub overtime_cost_per_hour: f64,
}

/// A validated order due date: the due instant (UTC) and the late penalty per
/// hour of tardiness.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedDue {
    pub due_at: chrono::DateTime<chrono::Utc>,
    pub late_penalty_per_hour: f64,
}

/// The trusted internal model produced by [`resolve`].
#[derive(Debug, Clone)]
pub struct Resolved {
    pub site_name: String,
    pub zone_name: String,
    pub zone: Tz,
    pub shift_patterns: Vec<ShiftPattern>,
    pub shift_instances: Vec<ShiftInstance>,
    pub resources: Vec<String>,
    pub downtime: Vec<ResolvedDowntime>,
    pub products: BTreeMap<String, Product>,
    /// product name -> quantity, merged across duplicate orders.
    pub orders: BTreeMap<String, u64>,
    /// The drum sequence of product names.
    pub sequence: Vec<String>,
    pub time_buffer_minutes: Option<i64>,
    pub recurring: bool,
    /// Sequence-dependent setup times per product transition.
    pub changeovers: ResolvedChangeovers,
    /// Validated learning-curve profiles: product name -> daily efficiency in
    /// micro-units (efficiency × [`EFFICIENCY_SCALE`], exact integers). Only
    /// products that declare a `learning_curve` appear here.
    pub learning_curves: BTreeMap<String, Vec<i64>>,
    /// Last materialized production date (for the next-production-date of deferred work).
    pub last_production_date: NaiveDate,
    /// Progressive-bundle size per product; only products whose order declares
    /// `transfer_batch_size` appear.
    pub transfer_batches: BTreeMap<String, u32>,
    /// Due date and late penalty per product, for the `overtime` analyzer.
    pub due: BTreeMap<String, ResolvedDue>,
    /// Validated per-resource overtime allowances, in resource name order.
    pub overtime: Vec<ResolvedOvertime>,
}

/// Decimal resolution of an efficiency or skill multiplier. The boundary
/// quantizes a fractional efficiency to this many micro-units so the schedule
/// can use exact integer ceiling arithmetic instead of floating-point division.
pub(crate) const EFFICIENCY_SCALE: i64 = 1_000_000;

/// Validate a learning-curve efficiency and quantize it to micro-units. The
/// value must be finite and lie in `(0, 1]`; a value that rounds to zero
/// micro-units is rejected rather than silently treated as no capacity.
fn efficiency_micro(e: f64, context: &str) -> Result<i64, BobbinError> {
    if !e.is_finite() {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            format!("{} must be a finite efficiency", context),
        ));
    }
    if e <= 0.0 || e > 1.0 {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            format!("{} must be in (0, 1], got {}", context, e),
        ));
    }
    let micro = (e * EFFICIENCY_SCALE as f64).round();
    if micro < 1.0 {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            format!(
                "{} rounds to zero efficiency; the resolution is 1e-6",
                context
            ),
        ));
    }
    Ok(micro as i64)
}

fn parse_time(s: &str) -> Result<NaiveTime, BobbinError> {
    NaiveTime::parse_from_str(s, "%H:%M")
        .or_else(|_| NaiveTime::parse_from_str(s, "%H:%M:%S"))
        .map_err(|_| {
            BobbinError::new(
                ErrorCode::InvalidInput,
                format!("invalid time '{}' (expected HH:MM or HH:MM:SS)", s),
            )
        })
}

fn parse_local_datetime(s: &str) -> Result<NaiveDateTime, BobbinError> {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").map_err(|_| {
        BobbinError::new(
            ErrorCode::InvalidInput,
            format!(
                "invalid local datetime '{}' (expected YYYY-MM-DDTHH:MM:SS)",
                s
            ),
        )
    })
}

/// Validate a changeover duration and quantize it to whole seconds. Setup
/// times accept fractional minutes; the second is the model's resolution, so
/// the boundary rounds to the nearest second deterministically.
fn changeover_seconds(minutes: f64, context: &str) -> Result<i64, BobbinError> {
    if !minutes.is_finite() {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            format!("{} must be a finite number of minutes", context),
        ));
    }
    if minutes < 0.0 {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            format!("{} must be non-negative, got {}", context, minutes),
        ));
    }
    let seconds = (minutes * 60.0).round();
    if !seconds.is_finite() || seconds > i64::MAX as f64 {
        return Err(BobbinError::new(
            ErrorCode::ArithmeticOverflow,
            format!("{} exceeds the supported duration range", context),
        ));
    }
    Ok(seconds as i64)
}

/// Resolve raw input into the trusted model, validating at the boundary.
pub fn resolve(input: &ScheduleInput) -> Result<Resolved, BobbinError> {
    let zone: Tz = input.site.zone.parse().map_err(|_| {
        BobbinError::new(
            ErrorCode::InvalidZone,
            format!("unknown IANA zone '{}'", input.site.zone),
        )
        .zone(&input.site.zone)
    })?;

    if input.resources.is_empty() {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            "at least one resource is required",
        ));
    }
    {
        let mut seen: std::collections::BTreeSet<&str> = Default::default();
        for r in &input.resources {
            if !seen.insert(r.as_str()) {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!("duplicate resource '{}'", r),
                ));
            }
        }
    }
    if input.production_dates.is_empty() {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            "at least one production date is required",
        ));
    }
    {
        let mut seen: std::collections::BTreeSet<NaiveDate> = Default::default();
        for d in &input.production_dates {
            if !seen.insert(*d) {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!("duplicate production date '{}'", d),
                ));
            }
        }
    }
    if let Some(buf) = input.time_buffer_minutes {
        if buf < 0 {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("time_buffer_minutes must be non-negative, got {}", buf),
            ));
        }
    }

    // Shift patterns.
    let mut shift_patterns = Vec::with_capacity(input.shifts.len());
    let mut seen_patterns: std::collections::BTreeSet<String> = Default::default();
    for sp in &input.shifts {
        if sp.resources.is_empty() {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("shift '{}' lists no resources", sp.name),
            ));
        }
        if !seen_patterns.insert(sp.name.clone()) {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("duplicate shift name '{}'", sp.name),
            ));
        }
        for r in &sp.resources {
            if !input.resources.iter().any(|x| x == r) {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!("shift '{}' references unknown resource '{}'", sp.name, r),
                ));
            }
        }
        shift_patterns.push(ShiftPattern {
            name: sp.name.clone(),
            start: parse_time(&sp.start)?,
            end: parse_time(&sp.end)?,
            resources: sp.resources.clone(),
        });
    }
    if shift_patterns.is_empty() {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            "at least one shift is required",
        ));
    }

    // Reason codes.
    let mut reason_codes: BTreeMap<String, DowntimeCategory> = BTreeMap::new();
    for rc in &input.reason_codes {
        if reason_codes.insert(rc.code.clone(), rc.category).is_some() {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("duplicate reason code '{}'", rc.code),
            ));
        }
    }

    // Materialize shift instances across the horizon.
    let mut shift_instances = Vec::new();
    for &date in &input.production_dates {
        for sp in &shift_patterns {
            shift_instances.push(materialize(sp, date, &zone, &input.site.zone, Fold::First)?);
        }
    }

    // Resolve downtime.
    let mut downtime = Vec::with_capacity(input.downtime.len());
    for d in &input.downtime {
        if !input.resources.iter().any(|r| r == &d.resource) {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("downtime references unknown resource '{}'", d.resource),
            )
            .resource(&d.resource));
        }
        let category = match reason_codes.get(&d.reason) {
            Some(c) => *c,
            None => {
                return Err(BobbinError::new(
                    ErrorCode::UnknownReasonCode,
                    format!("unknown reason code '{}'", d.reason),
                )
                .resource(&d.resource))
            }
        };
        if category != d.category {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!(
                    "reason code '{}' is {}, but downtime declares {}",
                    d.reason,
                    category.as_str(),
                    d.category.as_str()
                ),
            )
            .resource(&d.resource));
        }
        let start_local = parse_local_datetime(&d.start)?;
        let end_local = parse_local_datetime(&d.end)?;
        let start = resolve_required(&zone, start_local, Fold::First, &input.site.zone)?;
        let end = resolve_required(&zone, end_local, Fold::First, &input.site.zone)?;
        let interval = Interval::new(start, end)
            .map_err(|e| e.resource(&d.resource).zone(&input.site.zone))?;
        downtime.push(ResolvedDowntime {
            resource: d.resource.clone(),
            interval,
            reason: d.reason.clone(),
            category,
        });
    }

    downtime.sort_by_key(|d| d.interval.start);

    // Overlap validation: downtime events on the same resource must not overlap.
    for i in 0..downtime.len() {
        for j in (i + 1)..downtime.len() {
            let a = &downtime[i];
            let b = &downtime[j];
            if a.resource == b.resource && a.interval.overlaps(&b.interval) {
                return Err(BobbinError::new(
                    ErrorCode::OverlappingDowntime,
                    format!("downtime '{}' overlaps downtime '{}'", a.reason, b.reason),
                )
                .resource(&a.resource)
                .zone(&input.site.zone));
            }
        }
    }

    // Unattributed validation: downtime must be fully inside an available shift
    // interval of its resource.
    for d in &downtime {
        let covered = shift_instances
            .iter()
            .filter(|s| s.resources.iter().any(|r| r == &d.resource))
            .any(|s| {
                let iv = s.interval();
                iv.start <= d.interval.start && d.interval.end <= iv.end
            });
        if !covered {
            return Err(BobbinError::new(
                ErrorCode::UnattributedEvent,
                format!(
                    "downtime '{}' ({}) is not inside an available shift of '{}'",
                    d.reason, d.interval.start, d.resource
                ),
            )
            .resource(&d.resource)
            .zone(&input.site.zone));
        }
    }

    // Products and routes.
    let mut products = BTreeMap::new();
    for p in &input.products {
        if p.route.is_empty() {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("product '{}' has an empty route", p.name),
            ));
        }
        let mut route_resources: std::collections::BTreeSet<&str> = Default::default();
        for step in &p.route {
            if step.minutes == 0 {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "product '{}' has a zero-length route step on '{}'",
                        p.name, step.resource
                    ),
                ));
            }
            if step.minutes > i64::MAX as u64 {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "product '{}' route step on '{}' exceeds the supported duration",
                        p.name, step.resource
                    ),
                ));
            }
            if !input.resources.iter().any(|r| r == &step.resource) {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "product '{}' route references unknown resource '{}'",
                        p.name, step.resource
                    ),
                ));
            }
            if !route_resources.insert(step.resource.as_str()) {
                return Err(BobbinError::new(
                    ErrorCode::UnsupportedRoute,
                    format!(
                        "product '{}' route revisits resource '{}'; reentrant routes are out of v1 scope",
                        p.name, step.resource
                    ),
                )
                .resource(&step.resource));
            }
        }
        if products.insert(p.name.clone(), p.clone()).is_some() {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("duplicate product '{}'", p.name),
            ));
        }
    }

    // Learning curves: validate each declared profile into exact micro-units.
    let mut learning_curves: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for p in &input.products {
        if let Some(lc) = &p.learning_curve {
            if lc.daily_efficiency.is_empty() {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "product '{}' learning_curve.daily_efficiency must not be empty",
                        p.name
                    ),
                ));
            }
            let mut micros = Vec::with_capacity(lc.daily_efficiency.len());
            for (i, &e) in lc.daily_efficiency.iter().enumerate() {
                let context = format!(
                    "product '{}' learning_curve.daily_efficiency[{}]",
                    p.name, i
                );
                micros.push(efficiency_micro(e, &context)?);
            }
            learning_curves.insert(p.name.clone(), micros);
        }
    }

    // Orders.
    let mut orders: BTreeMap<String, u64> = BTreeMap::new();
    let mut transfer_batches: BTreeMap<String, u32> = BTreeMap::new();
    let mut due: BTreeMap<String, ResolvedDue> = BTreeMap::new();
    let mut seen_order_products: std::collections::BTreeSet<String> = Default::default();
    for o in &input.orders {
        if o.quantity == 0 {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("order for '{}' has zero quantity", o.product),
            ));
        }
        if !products.contains_key(&o.product) {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("order references unknown product '{}'", o.product),
            ));
        }
        // Progressive bundles: the batch is strictly positive and never
        // exceeds the order quantity (a batch larger than the order is a
        // full-lot transfer, spelled out by `quantity` itself). Duplicate
        // orders of a product merge into one, so they must agree on the batch
        // (both declare the same size, or both omit it).
        if let Some(batch) = o.transfer_batch_size {
            if batch == 0 {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "order for '{}' has transfer_batch_size 0; it must be at least 1",
                        o.product
                    ),
                ));
            }
            if u64::from(batch) > o.quantity {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "order for '{}' has transfer_batch_size {} greater than its quantity {}",
                        o.product, batch, o.quantity
                    ),
                ));
            }
        }
        let already_seen = seen_order_products.contains(&o.product);
        if already_seen {
            let previous = transfer_batches.get(&o.product).copied();
            if previous != o.transfer_batch_size {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "orders for '{}' declare conflicting transfer_batch_size values {:?} and {:?}",
                        o.product, previous, o.transfer_batch_size
                    ),
                ));
            }
        }
        seen_order_products.insert(o.product.clone());
        if let Some(batch) = o.transfer_batch_size {
            transfer_batches.insert(o.product.clone(), batch);
        }
        // Due date and late penalty (read only by the overtime analyzer). A
        // penalty without a due instant has nothing to penalize.
        if let Some(rate) = o.late_penalty_per_hour {
            if !rate.is_finite() {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "order for '{}' late_penalty_per_hour must be a finite number",
                        o.product
                    ),
                ));
            }
            if rate < 0.0 {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "order for '{}' late_penalty_per_hour must be non-negative, got {}",
                        o.product, rate
                    ),
                ));
            }
            if o.due_at.is_none() {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "order for '{}' declares late_penalty_per_hour without due_at",
                        o.product
                    ),
                ));
            }
        }
        let resolved_due = if let Some(d) = &o.due_at {
            let due_local = parse_local_datetime(d)?;
            let due_at = resolve_required(&zone, due_local, Fold::First, &input.site.zone)?;
            let rate = o.late_penalty_per_hour.unwrap_or(0.0);
            Some(ResolvedDue {
                due_at,
                late_penalty_per_hour: rate,
            })
        } else {
            None
        };
        if already_seen {
            let same_due = match (due.get(&o.product), &resolved_due) {
                (None, None) => true,
                (Some(prev), Some(curr)) => {
                    prev.due_at == curr.due_at
                        && prev.late_penalty_per_hour == curr.late_penalty_per_hour
                }
                _ => false,
            };
            if !same_due {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "orders for '{}' declare conflicting due_at or late_penalty_per_hour",
                        o.product
                    ),
                ));
            }
        } else if let Some(rd) = resolved_due {
            due.insert(o.product.clone(), rd);
        }
        let quantity = orders.entry(o.product.clone()).or_insert(0);
        *quantity = quantity.checked_add(o.quantity).ok_or_else(|| {
            BobbinError::new(
                ErrorCode::ArithmeticOverflow,
                format!(
                    "order quantity for '{}' overflows the supported range",
                    o.product
                ),
            )
        })?;
    }
    if orders.is_empty() {
        return Err(BobbinError::new(
            ErrorCode::InvalidInput,
            "at least one order is required",
        ));
    }

    // Drum sequence.
    let sequence: Vec<String> = if input.sequence.is_empty() {
        // Order of first appearance in `orders`.
        let mut seen = std::collections::BTreeSet::new();
        let mut seq = Vec::new();
        for o in &input.orders {
            if seen.insert(o.product.clone()) {
                seq.push(o.product.clone());
            }
        }
        seq
    } else {
        input.sequence.clone()
    };
    for name in &sequence {
        if !products.contains_key(name) {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("sequence references unknown product '{}'", name),
            ));
        }
        if !orders.contains_key(name) {
            return Err(BobbinError::new(
                ErrorCode::InvalidInput,
                format!("sequence product '{}' has no order", name),
            ));
        }
    }
    // The drum sequence must be a permutation of the ordered products: no
    // duplicates and no omission, so no order is silently dropped or doubled.
    {
        let mut seen: std::collections::BTreeSet<&str> = Default::default();
        for name in &sequence {
            if !seen.insert(name.as_str()) {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!("sequence lists product '{}' more than once", name),
                ));
            }
        }
        for name in orders.keys() {
            if !seen.contains(name.as_str()) {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!("sequence omits product '{}' which has an order", name),
                ));
            }
        }
    }

    let last_production_date = *input
        .production_dates
        .iter()
        .max()
        .expect("non-empty checked above");

    // Changeovers.
    let mut changeover_entries: BTreeMap<(String, String), i64> = BTreeMap::new();
    let mut default_changeover_seconds: Option<i64> = None;
    if let Some(co) = &input.changeovers {
        if let Some(d) = co.default_changeover_minutes {
            default_changeover_seconds = Some(changeover_seconds(d, "default_changeover_minutes")?);
        }
        for e in &co.entries {
            let from_known = products.contains_key(&e.from_product);
            let to_known = products.contains_key(&e.to_product);
            if !from_known || !to_known {
                if co.strict {
                    let unknown = if !from_known {
                        &e.from_product
                    } else {
                        &e.to_product
                    };
                    return Err(BobbinError::new(
                        ErrorCode::InvalidInput,
                        format!("changeover references unknown product '{}'", unknown),
                    ));
                }
                continue;
            }
            let context = format!(
                "changeover '{}' -> '{}' setup_minutes",
                e.from_product, e.to_product
            );
            let seconds = changeover_seconds(e.setup_minutes, &context)?;
            let key = (e.from_product.clone(), e.to_product.clone());
            if changeover_entries.insert(key, seconds).is_some() {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "duplicate changeover '{}' -> '{}'",
                        e.from_product, e.to_product
                    ),
                ));
            }
        }
    }

    // Overtime allowances.
    let mut overtime: Vec<ResolvedOvertime> = Vec::new();
    if let Some(ot) = &input.overtime {
        let mut seen: std::collections::BTreeSet<&str> = Default::default();
        for r in &ot.resources {
            if !seen.insert(r.resource.as_str()) {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!("duplicate overtime resource '{}'", r.resource),
                ));
            }
            if !input.resources.iter().any(|x| x == &r.resource) {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!("overtime references unknown resource '{}'", r.resource),
                ));
            }
            if r.max_overtime_minutes_per_day < 0 {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "overtime max_overtime_minutes_per_day for '{}' must be non-negative, got {}",
                        r.resource, r.max_overtime_minutes_per_day
                    ),
                ));
            }
            if !r.overtime_cost_per_hour.is_finite() {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "overtime overtime_cost_per_hour for '{}' must be a finite number",
                        r.resource
                    ),
                ));
            }
            if r.overtime_cost_per_hour < 0.0 {
                return Err(BobbinError::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "overtime overtime_cost_per_hour for '{}' must be non-negative, got {}",
                        r.resource, r.overtime_cost_per_hour
                    ),
                ));
            }
            overtime.push(ResolvedOvertime {
                resource: r.resource.clone(),
                max_overtime_minutes_per_day: r.max_overtime_minutes_per_day,
                overtime_cost_per_hour: r.overtime_cost_per_hour,
            });
        }
        overtime.sort_by(|a, b| a.resource.cmp(&b.resource));
    }

    Ok(Resolved {
        site_name: input.site.name.clone(),
        zone_name: input.site.zone.clone(),
        zone,
        shift_patterns,
        shift_instances,
        resources: input.resources.clone(),
        downtime,
        products,
        orders,
        sequence,
        time_buffer_minutes: input.time_buffer_minutes,
        recurring: input.recurring,
        changeovers: ResolvedChangeovers {
            entries: changeover_entries,
            default_seconds: default_changeover_seconds,
        },
        learning_curves,
        last_production_date,
        transfer_batches,
        due,
        overtime,
    })
}
