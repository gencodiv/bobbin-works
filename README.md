# ShiftLoom

Finite-capacity production scheduling for a small factory. ShiftLoom answers one
question: **which resource is the bottleneck, and how does the shift calendar and
its downtime change the answer?**

Every time fact in ShiftLoom is a half-open interval `[start, end)` on a
continuous UTC timeline. Shifts materialize from repeating patterns through an
IANA zone, so daylight saving and midnight crossings are exact. Downtime is an
interval with a reason code. Available time is the shift union minus downtime.
Load is the sum of demanded operation minutes. The bottleneck is the resource
whose load meets or exceeds its available time (the Theory of Constraints
definition).

ShiftLoom ships as a Rust library and a command-line tool.

## Install

Requires a stable Rust toolchain. Developed and tested against **Rust 1.99.0**;
the minimum supported Rust version (MSRV) is **1.74** (set by the current
dependency set, not separately CI-tested).

```bash
git clone https://github.com/gencodiv/shiftloom
cd shiftloom
cargo install --path .
```

Or, from crates.io once published:

```bash
cargo install shiftloom
```

## Quick start

Run the canonical acceptance fixture (the "Berlin" example from
[`docs/architecture.md`](docs/architecture.md), section 10):

```bash
shiftloom schedule --input examples/berlin.json
```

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

```bash
# Machine-readable JSON
shiftloom schedule --input examples/berlin.json --format json

# Capacity / bottleneck only
shiftloom capacity --input examples/berlin.json

# Validate input (exit 0 = valid)
shiftloom validate --input examples/berlin.json

# Verify daylight-saving elapsed time directly
shiftloom materialize --zone Europe/Berlin --date 2026-03-28 --start 22:00 --end 06:00
#   nominal minutes: 480
#   actual minutes:  420   (spring-forward skips an hour)
#   crosses DST:     true
```

## CLI

```
shiftloom schedule    -i FILE [-f human|json]   Full schedule and report
shiftloom capacity    -i FILE [-f human|json]   Capacity and bottleneck only
shiftloom validate    -i FILE                   Validate; exit 0 when valid
shiftloom materialize --zone Z --date D --start S --end E   Materialize one shift
```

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
      { "resource": "Assemble", "minutes": 1 } ] }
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

## Output guarantees

- **Available time** per resource = the union of its shift intervals minus its
  downtime intervals, measured in whole minutes.
- **Load (demand)** per resource = the sum of `quantity × minutes` for every
  route step that visits the resource.
- **Demand utilization** = load / available time (the planning ratio).
- **Actual utilization** = scheduled work / available time (after the rope
  releases only what fits). This is the difference between *demand placed on a
  resource* and *work the resource actually performs*.
- The **drum schedule** is minute-exact: work pauses across downtime and shift
  boundaries, and a unit is never split (a partially schedulable unit is
  deferred whole).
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
then on name. The capacity-constraint resource is the drum, and its available
minutes are the plant's constrained throughput. When no resource meets the
threshold, the plant has protective capacity and the constraint is market demand.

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
- A **bottleneck that is a middle operation**: the minute-exact drum timeline
  requires the bottleneck to be the first operation of every product's route
  (the standard Drum-Buffer-Rope case). Capacity and bottleneck detection are
  always computed; the downstream unit-transfer timeline follows resources after
  the drum.

## Buffer colors

The time buffer defaults to **half the drum makespan** (a v1 resolution of the
lead-time open question in the architecture document); set
`"time_buffer_minutes"` to override. Released orders are colored green (under
one third of the buffer consumed), yellow (one to two thirds), red (over two
thirds), or black (past due). Colors are informational, not a hard acceptance
number.

## Verification

From a clean checkout, reproduce the acceptance example and check the numbers
against the table above. Exercise one failure through the same interface, for
example overlapping downtime:

```bash
# Two Mill downtimes that overlap 09:00-09:30 are rejected.
shiftloom validate --input examples/overlap.json
# exit 1: OverlappingDowntime
```

See `cargo test` for the full acceptance suite.

## Development

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

## License

MIT. See [LICENSE](LICENSE).
