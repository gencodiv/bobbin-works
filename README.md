<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/bobbin-works-header-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/bobbin-works-header-light.svg">
    <img alt="Bobbin Works — Finite-capacity production scheduling library and CLI in Rust with half-open shift calendars, IANA DST zones, downtime, and bottleneck detection" src="assets/bobbin-works-header-light.svg" width="800">
  </picture>
</div>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#cli">CLI</a> ·
  <a href="#input">Input</a> ·
  <a href="#output-guarantees">Output guarantees</a> ·
  <a href="#time-zone-and-dst-semantics">DST semantics</a> ·
  <a href="#bottleneck-definition">Bottlenecks</a> ·
  <a href="docs/architecture.md">Architecture</a>
</p>

Finite-capacity production scheduling for a small factory. Bobbin Works answers one
question: **which resource is the bottleneck, and how does the shift calendar and
its downtime change the answer?**

Every time fact in Bobbin Works is a half-open interval `[start, end)` on a
continuous UTC timeline. Shifts materialize from repeating patterns through an
IANA zone, so daylight saving and midnight crossings are exact. Downtime is an
interval with a reason code. Available time is the shift union minus downtime.
Load is the sum of demanded operation minutes. The bottleneck is the resource
whose load meets or exceeds its available time (the Theory of Constraints
definition).

Bobbin Works ships as a Rust library and a command-line tool.

## Install

Requires a stable Rust toolchain. Developed and tested against **Rust 1.99.0**;
the minimum supported Rust version (MSRV) is **1.85** (the `clap` 4.6 dependency
uses `edition = "2024"`, which requires Rust 1.85; verified with
`cargo build --release --locked` on Rust 1.85.0).

Install directly from the `main` branch:

```bash
cargo install --git https://github.com/gencodiv/bobbin-works --locked
```

Or clone and build from a local checkout:

```bash
git clone https://github.com/gencodiv/bobbin-works
cd bobbin-works
cargo install --path . --locked
```

Or, from crates.io once published (not yet published):

```bash
cargo install bobbin-works --locked
```

## Quick start

Run the canonical acceptance fixture (the "Berlin" example from
[`docs/architecture.md`](docs/architecture.md), section 10):

```bash
bobbin-works schedule --input examples/berlin.json
```

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/bobbin-works-timeline-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/bobbin-works-timeline-light.svg">
    <img alt="Berlin shift schedule chart for 2026-01-05 (08:00-16:00 Europe/Berlin) showing Mill as the bottleneck with 450 min available vs 500 min demand, 09:00-09:30 PM-01 planned downtime, A x 40, B x 25, C x 5 released, and C x 5 deferred to 2026-01-06" src="assets/bobbin-works-timeline-light.svg" width="800">
  </picture>
</div>

The expected result, derived independently of the implementation, is:

| Quantity | Mill | Drill | Assemble |
| --- | --- | --- | --- |
| Available time | 450 min | 480 min | 480 min |
| Load (demand) | 500 min | 195 min | 85 min |
| Utilization (demand / available) | 111.1 % | 40.6 % | 17.7 % |

- **Bottleneck**: `Mill` (the only resource whose load meets capacity), shortfall
  **50 minutes** = 5 units of C.
- **Drum schedule (Mill)**: A × 40 runs `08:00 → 11:50` with a `09:00–09:30`
  pause; B × 25 runs `11:50 → 15:10`; C × 5 runs `15:10 → 16:00`.
- **Rope release**: 40 A, 25 B, and 5 C are released; **5 C are deferred** to the
  next production date `2026-01-06`.
- **Downstream**: Drill and Assemble do not constrain (195 < 480 and 85 < 480).

<p align="center">
  <img src="assets/bobbin-works-cli.png" alt="Terminal capture of bobbin-works schedule on examples/berlin.json and bobbin-works materialize across the Europe/Berlin 2026-03-28 spring-forward DST night shift showing 420 actual minutes vs 480 nominal minutes" width="840">
</p>

```bash
# Machine-readable JSON
bobbin-works schedule --input examples/berlin.json --format json

# Capacity / bottleneck only
bobbin-works capacity --input examples/berlin.json

# Validate input (exit 0 = valid)
bobbin-works validate --input examples/berlin.json

# Verify daylight-saving elapsed time directly
bobbin-works materialize --zone Europe/Berlin --date 2026-03-28 --start 22:00 --end 06:00
#   nominal minutes: 480
#   actual minutes:  420   (spring-forward skips an hour)
#   crosses DST:     true
```

## CLI

```
bobbin-works schedule    -i FILE [-f human|json]   Full schedule and report
bobbin-works capacity    -i FILE [-f human|json]   Capacity and bottleneck only
bobbin-works validate    -i FILE                   Validate; exit 0 when valid
bobbin-works materialize --zone Z --date D --start S --end E   Materialize one shift
```

The CLI keeps no state between invocations. Restarting the CLI or repeating a
command with unchanged input produces the same report.

## Input

Input is JSON. The full schema is visible in
[`src/model.rs`](src/model.rs) (`ScheduleInput`) and the
[`examples/`](examples/) directory.

```json
{
  "site": { "name": "Berlin", "zone": "Europe/Berlin" },
  "production_dates": ["2026-01-05"],
  "shifts": [
    { "name": "DAY", "start": "08:00", "end": "16:00",
      "resources": ["Mill", "Drill", "Assemble"] }
  ],
  "resources": ["Mill", "Drill", "Assemble"],
  "reason_codes": [ { "code": "PM-01", "category": "planned" } ],
  "downtime": [
    { "resource": "Mill", "start": "2026-01-05T09:00:00",
      "end": "2026-01-05T09:30:00", "reason": "PM-01", "category": "planned" }
  ],
  "products": [
    { "name": "A", "route": [
      { "resource": "Mill", "minutes": 5 },
      { "resource": "Drill", "minutes": 2 },
      { "resource": "Assemble", "minutes": 1 } ] },
    { "name": "B", "route": [
      { "resource": "Mill", "minutes": 8 },
      { "resource": "Drill", "minutes": 3 },
      { "resource": "Assemble", "minutes": 1 } ] },
    { "name": "C", "route": [
      { "resource": "Mill", "minutes": 10 },
      { "resource": "Drill", "minutes": 4 },
      { "resource": "Assemble", "minutes": 2 } ] }
  ],
  "orders": [
    { "product": "A", "quantity": 40 },
    { "product": "B", "quantity": 25 },
    { "product": "C", "quantity": 10 }
  ],
  "sequence": ["A", "B", "C"]
}
```

Time values are **local wall-clock in the site zone**, never fixed offsets.
`downtime.start` / `downtime.end` use `YYYY-MM-DDTHH:MM:SS`; shift times use
`HH:MM` (or `HH:MM:SS`).

Input is validated strictly at the boundary and rejected with a machine-readable
error code rather than silently corrected:

- Unknown top-level or nested fields are rejected (a misspelled key cannot
  silently drop its content).
- Duplicate resources, production dates, reason codes, shift names, and product
  names are rejected.
- The drum `sequence` must be a permutation of the ordered products: a partial
  sequence would drop orders and a duplicated entry would double them, so both
  are rejected.
- `time_buffer_minutes` must be non-negative.
- Route steps must have positive duration and must not revisit a resource.
- Order quantities and demand arithmetic are checked. An overflow is rejected
  with `ArithmeticOverflow` instead of wrapping. Buffer thresholds also use
  wide integer arithmetic.

## Output guarantees

- **Available time** per resource = the union of its shift intervals minus its
  downtime intervals, measured in whole minutes.
- **Load (demand)** per resource = the sum of `quantity × minutes` for every
  route step that visits the resource.
- **Demand utilization** = load / available time (the planning ratio).
- **Actual utilization** = scheduled work / available time (after the rope
  releases only what fits). This is the difference between *demand placed on a
  resource* and *work the resource actually performs*.
- Both utilization figures are **`null`** in JSON (and `n/a` in the human
  report) when a resource has no available time; a ratio with a zero divisor is
  undefined, not zero.
- The **drum schedule** is exact to the second. Timestamps keep their accepted
  precision; work consumes the exact available instants, so a unit may pause
  across downtime or a shift boundary — including mid-unit at a second-precision
  boundary — and resume in a later segment. Capacity and the schedule sum the
  same working durations: a zero shortfall always means the work fits. Minute
  counters in the reports truncate only at the aggregate. If the horizon cannot
  finish the whole unit, the drum defers that unit and all later units without
  releasing the partial work.
- **Downstream** operations also pause across the resource's own downtime and
  shift boundaries. If the horizon cannot finish a downstream unit, its remaining
  work appears in a labeled tail starting at the resource's final shift end
  after all declared downtime with precedence preserved. Out-of-range tail
  durations are rejected with `ArithmeticOverflow`; the `tail` flag and
  `spillover_minutes` record the overrun, and aggregate minute totals truncate
  to whole minutes.
- Intervals are half-open `[start, end)`. Adjacent intervals neither overlap nor
  leave a zero-width gap.

## Time-zone and DST semantics

- The primary sortable value is the instant in UTC; nothing is ordered by local
  wall clock.
- A site stores an IANA zone name, never a fixed offset.
- A shift pattern is a template; a shift instance is one materialized interval
  with a production date = the local date of its start (a night shift belongs to
  its start date).
- Duration is always derived from the two instants.
- Spring-forward shortens a crossing night shift (480 → 420 real minutes in the
  fixture); fall-back lengthens it (480 → 540). Such a shift carries a
  `crosses_dst` flag. A local time inside a spring-forward gap is rejected as
  nonexistent rather than silently normalized.

## Bottleneck definition

A resource is a bottleneck when its capacity is equal to or less than the demand
placed on it (Goldratt & Cox, *The Goal*). Over one planning horizon, the
bottleneck is the resource with the highest demand utilization whose load meets
or exceeds available time; ties break on the larger queued load (excess demand),
then on name. A resource with positive demand and zero available time has
infinite utilization and is the bottleneck. Ties are compared with exact integer
arithmetic (cross-multiplication), never floating-point rounding. The
capacity-constraint resource is the drum, and its available minutes are the
plant's constrained throughput. When no resource meets the threshold, the plant
has protective capacity and the constraint is market demand.

## Scope and limitations (v1)

In scope: shift definition and materialized instances; working-time resolution
including downtime; available/productive time (SEMI E10 state partition);
bottleneck detection; a deterministic drum schedule and rope release; buffer
colors; human and JSON reports.

Out of scope for v1:

- MRP/ERP (no bill-of-material explosion, purchasing, inventory valuation).
- Machine connectivity (no MQTT/OPC UA/Modbus).
- Constraint-solver optimization (the v1 scheduler is deterministic).
- OEE beyond the availability slice.
- Rostering/payroll/labor law.
- Resources with concurrency > 1 (one job at a time is assumed).
- A **bottleneck that is a middle operation**: the exact drum timeline
  requires the bottleneck to be the first operation of every product's route
  (the standard Drum-Buffer-Rope case). Capacity and bottleneck detection are
  always computed; the downstream unit-transfer timeline follows resources after
  the drum.
- **Reentrant routes** (a route that visits the same resource more than once)
  are rejected; the v1 downstream timeline assumes each resource is visited at
  most once per product.
- A **weekday or holiday calendar**: when `recurring` is true, the deferred
  `next_production_date` is the calendar day after the last production date,
  even when that day is a weekend or holiday. It is a nominal date, not proof of
  a future shift. Set `recurring` to `false` to omit the date, then schedule the
  deferred work later with explicit `production_dates`.

## Buffer colors

The time buffer defaults to **half the drum makespan**. Set
`"time_buffer_minutes"` to override. For each released product batch, elapsed
time runs from its first unit's start to its last unit's finish and includes
pauses. Working minutes exclude pauses and appear in `scheduled_minutes`.
Released orders are green under one third of the buffer, yellow from one third
to under two thirds, red from two thirds through the full buffer, and black past
the buffer. Colors are informational, not a hard acceptance number.

## Verification

From a clean checkout, reproduce the acceptance example and check the numbers
against the table above. Exercise one failure through the same interface, for
example overlapping downtime:

```bash
# Two Mill downtimes that overlap 09:00-09:30 are rejected.
bobbin-works validate --input examples/overlap.json
# exit 1: OverlappingDowntime
```

Run `cargo test --release --locked` for the full acceptance and regression suite.

## Development

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --release --locked
cargo build --release --locked
```

## License

Copyright (c) 2026 Genco Divrikli.

Dual-licensed:

- **Open Source:** GNU Affero General Public License v3.0 ([LICENSE](LICENSE)).
- **Commercial:** A separate commercial license is available from the copyright holder for proprietary / closed-source integration without AGPL-3.0 copyleft obligations.
