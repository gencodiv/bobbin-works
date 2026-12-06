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
bobbin-works schedule    -i FILE [-f human|json] [--svg FILE]   Full schedule and report
bobbin-works capacity    -i FILE [-f human|json]   Capacity and bottleneck only
bobbin-works validate    -i FILE                   Validate; exit 0 when valid
bobbin-works overtime    -i FILE [-f human|json]   Overtime cost vs late penalties
bobbin-works balance     -i FILE [-f human|json]   Balance a sewing line (RPW)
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

### Sequence-dependent changeovers (optional)

Add a `changeovers` object to consume setup time when a resource switches from
one product (style) to another. It is strictly optional: an input without it
behaves exactly as before, byte for byte.

```json
"changeovers": {
  "default_changeover_minutes": 10,
  "strict": true,
  "entries": [
    { "from_product": "A", "to_product": "B", "setup_minutes": 120 }
  ]
}
```

- `entries` is a directional matrix: `from_product` → `to_product` →
  `setup_minutes`. `from_style` / `to_style` are accepted aliases (the model's
  product is the garment style). A listed direction only fires for that
  direction; `A → B` does not imply `B → A`.
- `default_changeover_minutes` (optional) applies to transitions without an
  explicit entry. Without it, unlisted transitions consume no setup. An explicit
  entry of `0` overrides the default.
- `strict` (default `true`) rejects entries referencing unknown products;
  `false` ignores them so a shared matrix can cover more products than one input
  orders.
- `setup_minutes` accepts fractional minutes, quantized to whole seconds at the
  boundary. Negative, non-finite, duplicate-pair, and overflowing values are
  rejected with a machine-readable code.

Setup is consumed through the same interval engine as run work: it occupies the
resource's available time (shift union minus downtime), pauses across downtime
and shift boundaries, and resumes in later segments. It applies on the drum and
on every downstream resource that switches products; the first product on a
resource needs no setup. Setup is real demand, so it counts toward the bottleneck
load and both utilization ratios, but it is reported **separately** from run
minutes (`setup_demand_minutes`, `scheduled_setup_minutes`, and a `setups`
timeline) and from downtime. An incomplete drum setup defers the whole product
and every later product. A downstream setup that cannot finish inside the
resource's calendar receives a labeled tail past the final shift end, like a
downstream run tail: `in_shift_setup_seconds` and `spillover_setup_seconds`
partition it exactly, and only the in-shift part counts toward
`scheduled_setup_minutes` and actual utilization. See
[`docs/architecture.md`](docs/architecture.md)
ADR-002 for the design and a minute-by-minute worked example
(`examples/changeover.json`).

### Style learning-curve ramp-up (optional)

A new style does not run at standard efficiency on its first days. Add a
`learning_curve` to a product to model the multi-day ramp:

```json
{ "name": "Tee", "route": [ { "resource": "Line", "minutes": 8 } ],
  "learning_curve": { "daily_efficiency": [0.6, 0.8, 1.0] } }
```

- `daily_efficiency[d - 1]` is the efficiency on ramp day `d`; each value must be
  in `(0, 1]`. The last entry persists for every later day (so `[0.6, 0.8, 1.0]`
  means day 1 at 60%, day 2 at 80%, day 3+ at 100%).
- On day `d` the effective unit time is `ceil(base_seconds / efficiency_d)`,
  computed as an **exact integer ceiling** (the efficiency quantizes to
  micro-units at the boundary; no floating-point division). Negative, zero,
  `> 1`, non-finite, empty, and rounding-to-zero values are rejected with a
  machine-readable code.
- The day counter is **per resource and per style run**: it counts the distinct
  production dates on which the resource has started a unit of the style, begins
  at 1, and **resets when the resource switches to a different style**. A unit
  keeps the efficiency of the shift it *starts* in, even if it pauses overnight.
  The curve applies to every resource on the route, each ramping independently.
- The schedule consumes the ramped seconds through the same interval engine, so a
  ramped unit pauses across downtime and shift boundaries like any other work and
  defers whole if it cannot finish inside the horizon.
- A `ramp` report gives, per style, `nominal_run_seconds`, `effective_run_seconds`,
  and `ramp_loss_seconds` (their difference) — the true cost of short style runs
  versus batching. Demand and the bottleneck stay **nominal** (work content plus
  setup); the ramp loss is an execution cost surfaced separately, and
  `actual_utilization` reflects the real time spent.

When `learning_curve` is omitted the schedule is byte-identical to a schedule
without the feature. Run the worked example (`examples/learning_curve.json`):

```bash
bobbin-works schedule --input examples/learning_curve.json
```

Tee (base 8 min, profile `[0.6, 0.8, 1.0]`) runs 36 units on day 1 (800 s each),
48 on day 2 (600 s), 6 on day 3 (480 s); after a 16-min changeover Polo resets to
day 1 (960 s) for 26 units, then 4 at 480 s. Hand-derived ramp loss: Tee
`60480 − 43200 = 17280 s`, Polo `26880 − 14400 = 12480 s`. See ADR-003 section 9
for the full day-by-day table.

### Progressive transfer bundles (optional)

A garment sewing line rarely waits for the whole lot before passing work
downstream: operators finish a **bundle** of garments and hand it to the next
station while the upstream station keeps sewing. Add `transfer_batch_size` to
an order to model this progressive bundle flow:

```json
"orders": [ { "product": "Tee", "quantity": 6, "transfer_batch_size": 2 } ]
```

- `transfer_batch_size` must be `>= 1` and `<= quantity`; `0`, a value above
  the quantity, and conflicting values on duplicate orders of the same style
  are rejected with `InvalidInput`.
- The drum keeps sewing **unit by unit** (its timeline, rope release, and
  buffer colors are unchanged). A downstream operation moves a whole bundle:
  it starts as soon as the bundle's **last** unit finishes at the upstream
  station (and the resource is free), and consumes `B × step time` as one
  operation, exact to the second through the same interval engine. The final
  bundle carries the remainder (`quantity mod B`) and may be shorter.
- A bundle operation reports `unit` (its lowest unit index) and `units` (its
  size). Unit-transfer operations always carry one unit and **omit** `units`,
  so legacy JSON is byte-identical.
- Changeovers fire on style switches exactly as before (a bundle is one
  product run). With a learning curve, every unit of a bundle consumes the
  ramp day of the **bundle's start instant** — one operation, one start day —
  and the ramp report sums the bundle's nominal and effective seconds.
- Bundles pause across downtime and shift boundaries like any work; work
  beyond the horizon receives the same labeled tail. Precedence is preserved:
  a bundle's step `k` starts no earlier than its step `k−1` end, and a
  resource never runs two operations at once.
- A `flow` summary reports, per style: the batch size, released units, exact
  `peak_wip_units`, and total/average lead time; and overall peak WIP, average
  lead time, and makespan (first drum start → last completion). A unit is in
  WIP over the half-open interval `[its drum finish, its bundle's final
  completion)` — waiting inside an unfinished bundle counts as WIP. Deferred
  units never enter the flow. The block is omitted when no order declares a
  batch.

When `transfer_batch_size` is omitted the schedule is byte-identical to a
schedule without the feature. Run the worked example
(`examples/transfer_batch.json`): Tee, Sew 10 min → Finish 5 min, quantity 6,
bundles of 2, one DAY 08:00–16:00 (UTC):

| Bundle | Units | Released (drum) | Finish window |
| --- | --- | --- | --- |
| b1 | 1–2 | 08:20 | 08:20–08:30 |
| b2 | 3–4 | 08:40 | 08:40–08:50 |
| b3 | 5–6 | 09:00 | 09:00–09:10 |

Hand-derived: makespan **4200 s** (08:00 → 09:10) vs **5400 s** for full-lot
transfer (`B = 6`, Finish 09:00–09:30); peak WIP **2** units; lead times
20/10/20/10/20/10 min → total **5400 s**, average **900 s**. See ADR-004 for
the design options and invariants.

## Overtime cost vs late penalty (`overtime`)

`bobbin-works overtime` answers a planner's question: *is paying overtime
cheaper than paying the late penalty?* It takes a normal schedule input plus
optional due dates and overtime allowances:

```json
"orders": [
  { "product": "A", "quantity": 15,
    "due_at": "2026-01-06T12:20:00", "late_penalty_per_hour": 40.0 }
],
"overtime": {
  "resources": [
    { "resource": "Finish", "max_overtime_minutes_per_day": 120,
      "overtime_cost_per_hour": 15.0 }
  ]
}
```

- `due_at` is local wall-clock `YYYY-MM-DDTHH:MM:SS` in the site zone (DST
  gaps are rejected). `late_penalty_per_hour` requires `due_at`; duplicate
  orders for the same product must agree on due-date presence and penalty
  rate; both rates and `overtime_cost_per_hour` must be finite and
  non-negative, and `max_overtime_minutes_per_day` non-negative. Unknown or
  duplicate overtime resources are rejected. All commands share this input
  validation, while `schedule`, `capacity`, and `validate` ignore the validated
  due-date and overtime fields for scheduling behavior, so adding valid fields
  changes no existing output.
- An extension grants one resource up to its cap of extra minutes after its
  **last shift of each production date**, as a resource-specific overtime
  fragment — other resources sharing the shift pattern stay nominal.
- Tardiness is measured on the order's **last released unit's completion**
  (final route step end, tails included): `max(0, completion − due_at)`.
  Deferred units have no completion inside the horizon; their quantity is
  reported separately. Orders without `due_at` carry no tardiness.
- The analyzer compares the **baseline** (zero overtime) against the extended
  plan found by a deterministic exact re-scheduling search: every candidate
  extension is evaluated by **re-running the exact scheduler**, never
  estimated. The search minimizes total tardiness first and total late penalty
  second, granting single-minute steps first and falling back to multi-minute
  and synchronized same-date multi-resource probes (narrowed heuristically by
  binary halving, which does not exhaustively guarantee the earliest effective
  step when deferred-unit releases make tardiness non-monotone) when no single
  minute improves the objective, then removing unneeded minutes and
  **verifying** that removing any remaining granted minute worsens the
  outcome. The result is a verified coordinate-wise minimum
  (`verified_minimal`), not a claim of global optimality; extensions that would
  make the schedule infeasible (e.g. move the bottleneck to a middle operation)
  are skipped, and non-finite monetary totals fail with `ArithmeticOverflow`.
- The report gives baseline vs extended makespan, per-order completion and
  tardiness, overtime minutes/hours/cost per resource, `penalty_saved`, and
  `net_cost_delta = overtime cost − penalty saved` (negative saves money), in
  deterministic JSON and a human-readable table. Granted minutes are paid at
  the hourly rate even if work does not ultimately fill them.

Run the worked example (`examples/overtime_plan.json`): A, Sew 20 min →
Finish 60 min, quantity 15, two DAY shifts 08:00–16:00 (UTC) on Jan 5–6, due
Jan 6 12:20 at 40/h; Finish may extend 120 min/day at 15/h.

| Quantity | Baseline | Extended |
| --- | --- | --- |
| Last completion | Jan 6 15:20 | Jan 6 13:20 |
| Tardiness | 3 h (10800 s) | 1 h (3600 s) |
| Late penalty | 120.00 | 40.00 |
| Makespan | 112800 s | 105600 s |
| Overtime | 0 | Finish Jan 5 +120 min (2 h, 30.00) |

Hand-derived: unit 8 splits 15:20–16:00 + Jan 6 08:00–08:20 at baseline; the
120-minute Jan 5 extension pulls the chain forward so unit 10 splits
17:20–18:00 + Jan 6 08:00–08:20. Jan 6 needs no extension (work ends inside
the nominal shift) and is never granted. **Penalty saved 80.00, net cost delta
−50.00.** `tests/overtime.rs::hand_traced_worked_example` asserts every value.

## Line balancing (`balance`)

`bobbin-works balance` assigns a style's operations to sewing stations with the
deterministic Ranked Positional Weight heuristic (Helgeson & Birnie, 1961),
respecting precedence, machine compatibility, and an exact takt time. It is a
separate input schema from `schedule`.

```json
{
  "style": "Dress-101",
  "available_shift_minutes": 480,
  "target_daily_output": 400,
  "operations": [
    { "id": "a", "name": "Join shoulders",   "smv_minutes": 0.6, "machine_type": "overlock",      "predecessors": [] },
    { "id": "b", "name": "Attach collar",    "smv_minutes": 1.0, "machine_type": "single-needle", "predecessors": ["a"] },
    { "id": "c", "name": "Set sleeves",      "smv_minutes": 0.8, "machine_type": "overlock",      "predecessors": ["a"] },
    { "id": "d", "name": "Close side seams", "smv_minutes": 1.2, "machine_type": "overlock",      "predecessors": ["b", "c"] },
    { "id": "e", "name": "Hem bottom",       "smv_minutes": 0.6, "machine_type": "single-needle", "predecessors": ["d"] },
    { "id": "f", "name": "Final inspection", "smv_minutes": 0.4, "machine_type": "manual",        "predecessors": ["e"] }
  ]
}
```

- Give **either** `target_daily_output` (takt = `available_shift_minutes /
  target`) **or** an explicit `takt_time_minutes`, not both.
  `target_daily_output` with `available_shift_minutes` models a **single shift
  per day**: the target is the number of units demanded within that one shift.
  For a multi-shift day, pass the total available minutes of all shifts as
  `available_shift_minutes`, or set `takt_time_minutes` explicitly.
- `station_count` (optional) is an upper bound; if the assignment needs more, the
  balance is rejected as `InfeasibleBalance`.
- Each operation needs a unique `id`, a positive finite `smv_minutes`, a
  `machine_type`, and known `predecessors`. A cyclic precedence graph is rejected
  as `CyclicPrecedence`; an operation whose SMV exceeds the takt is rejected as
  `InfeasibleBalance`.
- A station is one machine: all its operations share a `machine_type`, and
  station index never decreases along a precedence edge.

Run the canonical example (`examples/balance.json`):

```bash
bobbin-works balance --input examples/balance.json
```

The expected result, derived independently of the implementation (takt
480/400 = 1.2 min, total SMV 4.6 min, theoretical minimum `ceil(4.6/1.2)` = 4
stations):

| Station | Machine | Ops | Cycle (min) | Idle (min) |
| --- | --- | --- | --- | --- |
| S1 | overlock | a | 0.6 | 0.6 |
| S2 | single-needle | b | 1.0 | 0.2 |
| S3 | overlock | c | 0.8 | 0.4 |
| S4 | overlock | d | 1.2 | 0.0 |
| S5 | single-needle | e | 0.6 | 0.6 |
| S6 | manual | f | 0.4 | 0.8 |

- **Bottleneck station**: `S4` (cycle 1.2 min).
- **Line balance efficiency**: `4.6 / (6 × 1.2)` = **63.9 %**; **balance delay**
  36.1 %.
- **Theoretical max throughput**: `480 / 1.2` = **400 units per shift**.
- Actual stations (6) exceed the theoretical minimum (4) because precedence and
  machine compatibility fragment the line; both numbers are reported.

All arithmetic is exact: SMV quantizes to whole seconds and every takt comparison
uses integer cross-multiplication, never floating-point rounding. RPW is a
heuristic, not an optimal SALBP-1 solver; see ADR-002 for the alternatives
considered.

### Operator skill matrix (optional)

Add `operators` to staff the balanced stations with real operators and report the
achievable throughput:

```json
"operators": [
  { "id": "anna", "skills": { "overlock": 1.25 } },
  { "id": "ben",  "skills": { "overlock": 1.0 } },
  { "id": "cara", "skills": { "overlock": 0.8 } },
  { "id": "dan",  "skills": { "single-needle": 1.5 } },
  { "id": "eve",  "skills": { "single-needle": 1.0 } },
  { "id": "fay",  "skills": { "manual": 1.0 } }
]
```

- Each skill maps a `machine_type` to an **efficiency multiplier**: the operator's
  effective cycle on a station of that machine is `station_cycle / multiplier`.
  A multiplier above 1 is faster than standard, below 1 slower; it must be
  positive. An operator may be cross-skilled on several machine types.
- One qualified operator is assigned to **every** station, minimizing the
  bottleneck effective cycle time (the largest `station_cycle / multiplier`).
  This is the exact minimax (bottleneck) assignment, solved by threshold search
  plus bipartite matching — not a greedy heuristic. Equal-effective operators
  tie-break deterministically on the **lower operator id**.
- The station packing is the unchanged RPW assignment; the skill matrix staffs
  those stations, it does not re-balance them.
- If the stations cannot all be staffed — too few operators, or a `machine_type`
  without enough skilled operators — the balance is rejected as
  `InfeasibleBalance` with a message naming the cause. Duplicate or empty
  operator ids and non-positive / non-finite multipliers are rejected.
- Each station reports `assigned_operator`, `operator_efficiency`, and
  `effective_cycle_minutes`; the line reports `effective_bottleneck_station`,
  `effective_bottleneck_cycle_time_minutes`, `effective_throughput_per_shift`
  (`available_shift_minutes / effective_bottleneck_cycle`), and
  `effective_balance_efficiency` (`sum(effective_cycle) / (stations ×
  effective_bottleneck_cycle)`). The nominal fields are unchanged.

When `operators` is omitted the balance is byte-identical to a balance without the
feature. Run the worked example (`examples/balance_skilled.json`):

```bash
bobbin-works balance --input examples/balance_skilled.json
```

The fastest overlock operator (anna, 1.25) takes the largest overlock station
(S4, 1.2 min), so the effective bottleneck is `1.2 / 1.25 = 0.96 min`, effective
throughput `480 / 0.96 = 500` units/shift (nominal 400), and effective balance
efficiency 72.5%. See ADR-003 section 9 for the full assignment table.

## SVG Gantt timeline (`schedule --svg`)

`bobbin-works schedule --input FILE --svg gantt.svg` writes a clean,
self-contained, zero-dependency SVG Gantt chart alongside the normal report:

```bash
bobbin-works schedule --input examples/berlin.json --svg gantt.svg
```

- One lane per resource (the drum first, then downstream resources in name order).
- Shift windows, downtime blocks, changeover setup segments, and product run bars,
  all in **site local time**. Bars are positioned by real instants, so elapsed
  time is exact across a daylight-saving transition.
- A run or setup that tails past the resource's final shift end is drawn lighter
  and dashed, so **spillover is never mistaken for in-shift work**.
- Products take a fixed palette in first-appearance order; a legend explains the
  colors, setup, spillover, downtime, and shift. Names are XML-escaped.
- The chart is a pure projection of the schedule: the same input always produces
  byte-identical SVG, and it changes no schedule number. Without `--svg` the CLI
  is unchanged.

## Output guarantees

- **Available time** per resource = the union of its shift intervals minus its
  downtime intervals, measured in whole minutes.
- **Load (demand)** per resource = the sum of `quantity × minutes` for every
  route step that visits the resource.
- **Demand utilization** = load / available time (the planning ratio).
  Bottleneck eligibility, shortfall, and utilization are computed in exact
  integer seconds; the reported minute fields truncate once at the aggregate
  (shortfall rounds up, so a sub-minute deficit is never reported as zero).
  A resource at 94.1% utilization is never mistaken for a saturated one.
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
- **Setup (changeover) time** is reported separately from run minutes and from
  downtime: `setup_demand_minutes` and `scheduled_setup_minutes` in the capacity
  table, and a `setups` timeline per resource. Both utilization ratios include
  setup (it is real demand); `demand_minutes` and `scheduled_minutes` stay
  run-only. Setup seconds sum exactly across all changeovers on a resource
  before converting to minutes once at the aggregate, and
  `scheduled_setup_minutes` counts only setup placed inside the calendar —
  post-shift setup spillover is reported separately, never as in-shift work.
  When no changeovers are present these fields are zero and omitted
  from JSON, so output is byte-identical to a schedule without the feature.
- **Learning-curve ramp-up** is reported per style as `nominal_run_seconds`,
  `effective_run_seconds`, and `ramp_loss_seconds` (their difference, always
  `>= 0`). The effective unit time is an exact integer ceiling
  `ceil(base_seconds / efficiency_d)`; demand and the bottleneck stay nominal,
  and a ramped unit that cannot finish inside the horizon defers whole. When no
  product declares a curve the `ramp` block is omitted and the schedule is
  byte-identical to a schedule without the feature.
- **Progressive transfer bundles** move `transfer_batch_size` units as one
  downstream operation; unit counts conserve exactly (the `units` fields of a
  style's operations on every route step sum to its released quantity), a
  resource never runs two operations or setups at once, and the `flow` block
  reports exact peak WIP and lead times from half-open
  `[drum finish, final completion)` intervals. When no order declares a batch
  the `flow` block and the `units` field are omitted and the schedule is
  byte-identical to a schedule without the feature.
- **Overtime analysis** (`overtime` subcommand) reports only exact
  consequences of re-running the scheduler: every tardiness, makespan, and
  cost figure derives from scheduled instants, and `verified_minimal` certifies
  that each granted overtime minute was checked necessary by removing it and
  re-scheduling. Due dates and overtime allowances are ignored by `schedule`,
  `capacity`, and `validate`.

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
then on name. Load is run demand **plus setup (changeover) demand** — setup is
real demand on the resource. A resource with positive demand and zero available
time has infinite utilization and is the bottleneck. Ties are compared with exact
integer arithmetic (cross-multiplication), never floating-point rounding. The
capacity-constraint resource is the drum, and its available minutes are the
plant's constrained throughput. When no resource meets the threshold, the plant
has protective capacity and the constraint is market demand.

## Scope and limitations (v1)

In scope: shift definition and materialized instances; working-time resolution
including downtime; available/productive time (SEMI E10 state partition);
bottleneck detection; a deterministic drum schedule and rope release; buffer
colors; sequence-dependent changeover (setup) matrices; deterministic
sewing-line / multi-station balancing (RPW); per-style learning-curve ramp-up;
operator skill-matrix assignment (exact minimax); progressive transfer-bundle
flow with exact WIP and lead-time reporting; overtime cost vs late-penalty
analysis (verified coordinate-wise minimal extensions); a self-contained SVG
Gantt timeline export; human and JSON reports.

Out of scope for v1:

- MRP/ERP (no bill-of-material explosion, purchasing, inventory valuation).
- Machine connectivity (no MQTT/OPC UA/Modbus).
- Constraint-solver optimization (the v1 scheduler is deterministic). Line
  balancing uses the RPW heuristic, not an exact SALBP-1 solver; the theoretical
  minimum station count is reported alongside the actual count.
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

Reproduce the changeover and line-balance worked examples (ADR-002 section 8)
and check them against the tables above:

```bash
# Setup A->B (120 min) spans the 09:00-09:30 downtime and the 10:00-11:00 shift
# gap; Mill available 210 = run 90 + setup 120, shortfall 0.
bobbin-works schedule --input examples/changeover.json

# Dress-101: takt 1.2 min, 6 stations, bottleneck S4, efficiency 63.9%.
bobbin-works balance --input examples/balance.json

# Failure paths through the same public interface:
#   a cyclic precedence graph -> exit 1: CyclicPrecedence
#   an operation SMV above the takt -> exit 1: InfeasibleBalance
#   a negative changeover -> exit 1: InvalidInput
```

Reproduce the Wave 2 worked examples (ADR-003 section 9) and check them against
the tables above:

```bash
# Multi-day ramp: Tee loss 17280 s, Polo loss 12480 s, nothing deferred.
bobbin-works schedule --input examples/learning_curve.json

# The same schedule as a portable SVG Gantt chart.
bobbin-works schedule --input examples/learning_curve.json --svg gantt.svg

# Skilled Dress-101: effective bottleneck S4 0.96 min, throughput 500, eff. 72.5%.
bobbin-works balance --input examples/balance_skilled.json

# Failure paths through the same public interface:
#   an efficiency outside (0, 1] -> exit 1: InvalidInput
#   a machine type with no qualified operator -> exit 1: InfeasibleBalance
```

Reproduce the Wave 3 worked examples (ADR-004 section 9) and check them against
the tables above:

```bash
# Bundles of 2: makespan 4200 s, peak WIP 2, average lead time 900 s.
bobbin-works schedule --input examples/transfer_batch.json

# Overtime: Finish Jan 5 +120 min, penalty saved 80.00, net cost delta -50.00.
bobbin-works overtime --input examples/overtime_plan.json

# Failure paths through the same public interface:
#   transfer_batch_size 0 or > quantity -> exit 1: InvalidInput
#   a negative overtime rate or cap     -> exit 1: InvalidInput
#   an f64-overflowing rate literal     -> exit 1: parse error
```

Run `cargo test --release --locked` for the full acceptance and regression suite
(including `tests/changeover.rs`, `tests/balance.rs`, `tests/learning_curve.rs`,
`tests/skill_matrix.rs`, `tests/gantt.rs`, `tests/transfer_batch.rs`, and
`tests/overtime.rs`).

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
