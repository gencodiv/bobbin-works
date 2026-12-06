# Bobbin Works ADR-001: Shift, Downtime, and Bottleneck Scheduling Core

- Status: Accepted (proposed)
- Date: 2026-12-05
- Driver: founding architecture decision
- Scope: Bobbin Works, an English open source manufacturing scheduling project

## 1. Goal and problem

Bobbin Works answers one question for a small factory: which resource is the bottleneck, and how does the shift calendar and its downtime change the answer.

The factory runs shifts, machines stop, and some stops are planned while others are not. A scheduler wants the machine whose capacity cannot cover the demand placed on it, the exact clock time each order runs, and the orders that must wait for the next shift. Getting the clock arithmetic wrong silently corrupts every downstream number.

This ADR fixes the domain boundaries, the time calendar semantics, the bottleneck definition, and the error handling contract. It picks between two competing designs and ends with an exact worked acceptance example the implementation must reproduce.

## 2. Grounding: primary sources

The bottleneck concept comes from the Theory of Constraints (TOC). Goldratt and Cox define it in *The Goal: A Process of Ongoing Improvement* as "a resource whose capacity is equal to or less than the demand placed upon it", with every other resource a non-bottleneck whose capacity exceeds demand. The scheduling discipline is Drum-Buffer-Rope (DBR), described by Goldratt and Fox in *Drums, Buffers and Ropes* (DOI 10.4324/9780429333705-50). The capacity-constraint resource (CCR) is the drum, its rate sets the pace for the plant, a time buffer sits in front of it, and the rope releases material only at the drum's rate. Goldratt's *Computerized shop floor scheduling* (DOI 10.1080/00207548808947875) records the same mechanism from the OPT implementation.

Buffer management from *The Goal* gives the priority colors. A batch whose elapsed time since release is under one third of the time buffer is green, one third to two thirds is yellow, over two thirds is red, and past due is black. The time buffer starts at half the current lead time.

The downtime vocabulary comes from SEMI E10, which defines six mutually exclusive equipment states: productive (PRD), standby (SBY), engineering (ENG), scheduled downtime (SDT), unscheduled downtime (UDT), and nonscheduled (NST). SEMI E79 builds OEE on top of E10 as availability efficiency times operational efficiency times rate efficiency times quality efficiency, with downtime defined as accumulated time the equipment is not available to perform its intended function. Bobbin Works adopts the E10 state partition and uses only the availability slice of E79. OEE itself is out of scope here.

The ISA-95 / IEC 62264 level model places manufacturing operations management (MOM) at level 3 between ERP (level 4) and process control (levels 0 through 2). Bobbin Works targets the level 3 scheduling activity and treats levels 0 through 2 as input sources, never as things it implements.

## 3. Grounding: similar open source implementations

frePPLe is the closest reference for the calendar-and-capacity part. It models a calendar as a default value plus priority-ordered buckets, each bucket carrying a value, a start and end date, a weekday bit pattern, and a start and end time. A resource has an availability calendar, and the working hours are the intersection of the resource calendar and its location calendar. Resources split into default, time-bucket, quantity-bucket, and infinite types. frePPLe's own discussion #685 shows the fidelity limit of a calendar-value model: an efficiency change inside one long operation is applied only at the operation's start, not per interval.

Libre (Spruik) is an open source MES on Grafana, InfluxDB, and Postgres. It pushes machine state into availability and performance buckets and computes OEE with downtime Pareto analysis. OpenMES is an ISA-95 aligned AGPL MES that reports OEE per line and per shift. FoaMES is a Frappe app with a shift-pattern model for OEE. DigitME2's `oee_server` exposes a machine state-change API that rejects setting a machine up with no job via HTTP 409. EDMES splits a factory MES into microservices with MQTT telemetry and an OEE service that opens and closes stops from run-mode signals.

Timefold (the OptaPlanner continuation) models employee shift scheduling as a constraint problem with hard constraints such as no-overlapping-shifts and soft constraints such as fairness. It proves the roster side of shift scheduling, but Bobbin Works does not optimize rosters. The constraint-solver path is an integration point, not the v1 core.

The timezone and shift-instance semantics come from published shift calendar data models. The recurring guidance is to store the instant in a universal reference, store the IANA zone of the site rather than an offset, store the offset in effect at write time, store the local wall clock string for reconciliation, and materialize shift boundaries as instants rather than recomputing them from a repeating local-time pattern. A night shift's production date is the local date of its start. Spring-forward shortens a nominal 8 hour night shift to 7 real hours and fall-back lengthens it to 9.

## 4. Two designs compared

### Design A: interval timeline (single source of truth)

Every time fact is a half-open interval `[start, end)` on a continuous UTC timeline. A shift materializes as an interval with an owner state. A downtime event is an interval with a reason code. An operation is an interval of run time on a resource. The calendar is the union of shift intervals per resource. Available time is that union minus downtime intervals. Load is the sum of operation intervals. Bottleneck detection compares load to available time over the same instants. Buckets, when a report needs them, are a derived projection of the interval set, never a second source of truth.

### Design B: bucket capacity (discrete capacity per period)

Time is divided into fixed buckets per shift, day, or week. Each bucket carries a capacity scalar in hours or units, frePPLe-style. Shifts fill the buckets, downtime subtracts from a bucket, and the bottleneck is the bucket with the highest load to capacity ratio. This is simple and proven for rough-cut capacity planning, but the bucket is the unit of account. A downtime that crosses two buckets must be split, a long operation crossing a shift boundary keeps one efficiency value for its whole run (frePPLe discussion #685), and wall-clock subtraction across a daylight saving transition returns a wrong denominator.

### Comparison

| Dimension | Design A: interval timeline | Design B: bucket capacity |
| --- | --- | --- |
| Daylight saving and midnight | Exact via instants plus IANA zone | Wrong unless buckets are materialized as instants too |
| Long operation crossing a shift | Splits per interval with per-interval efficiency | One efficiency value for the whole run |
| Downtime crossing a boundary | One interval, no split | Manual split across buckets |
| Bottleneck basis | Real instants, exact minutes | Bucket totals, period granularity |
| Public surface | Interval plus calendar query | Bucket arithmetic plus calendar query |
| Proven precedent | Shift materialization literature | frePPLe calendar buckets |

The two designs converge on one point. A bucket model becomes correct only when its buckets are themselves materialized half-open intervals on a UTC timeline. At that point it is Design A with a reporting projection layered on top. So the honest reading is that Design B is a correct subset of Design A with lower fidelity, not a rival with different semantics.

## 5. Decision

Bobbin Works uses Design A, the interval timeline, as its single source of truth.

Every shift, downtime event, and operation is a half-open interval `[start, end)` with an owner. The calendar, available time, load, and bottleneck are all derived from this one interval set. Bucket views exist only as a derived projection for reports, per the principle that a hand-synced second representation is a defect. This is the `model-the-domain` choice: the domain is time on a timeline, so the structure is intervals, not a pile of bucketed scalars.

The time semantics decide it. The task demands exact calendar semantics, and only instants survive a daylight saving transition or a midnight-crossing shift. Bucket arithmetic over wall-clock times does not. Choosing Design B would force Bobbin Works to re-implement Design A inside its buckets to get the DST cases right, which is the `redesign-from-first-principles` smell of bolting fixes onto a wrong base.

## 6. Domain boundaries

In scope:

- Shift definition from a repeating pattern, and the materialized shift instance.
- Working-time resolution per resource, including downtime and non-scheduled time.
- Downtime and stop events with classification into planned or unplanned and a reason code.
- Available and productive time per resource, using the SEMI E10 state partition.
- Bottleneck identification with the TOC capacity-versus-demand definition.
- A deterministic drum schedule and rope release plan with buffer-management priority colors.

Out of scope for v1:

- Full MRP and ERP. No bill-of-material explosion, purchasing, or inventory valuation. That is ISA-95 level 4.
- Machine connectivity. No MQTT, OPC UA, or Modbus ingestion. Telemetry arrives as already-parsed events at the boundary. That is levels 0 through 2.
- Constraint-solver optimization. No Timefold-style re-optimization of the schedule. The v1 scheduler is deterministic.
- OEE beyond the availability slice. Rate and quality efficiencies from SEMI E79 are out. OEE is a downstream consumer of this model, not part of it.
- Rostering, payroll, and labor law. Bobbin Works schedules machines, not people.

## 7. Time calendar semantics

The calendar uses these storage rules.

- The primary sortable value is the instant in UTC. Nothing is ordered by local wall clock.
- Every site carries an IANA zone name, never a fixed offset. An offset is wrong for part of every year in a DST zone.
- Shift and downtime inputs carry local wall-clock strings. The resolver converts them to UTC instants through the site zone.
- Shift instances store UTC instants and the production date. The resolved model retains the IANA zone name, and the original input retains the local wall-clock strings for reconciliation.
- A record with no zone is rejected. A missing zone is a defect, not a default.

A shift pattern is a template. A shift instance is one materialized half-open interval with a production date. The production date is the local date of the shift start, so a night shift starting 22:00 Saturday belongs to Saturday and does not split across two report days.

Duration is always derived from the two instants. No field accepts a typed duration next to the instants, because a typed duration can disagree with the instants it sits beside.

Daylight saving is handled by the zone, not by shift logic. Spring-forward shortens the crossing night shift to 7 real hours. Fall-back lengthens it to 9. A shift that crosses a transition carries a visible flag so reports and reviewers know the anomaly was deliberate. A local time that falls inside a spring-forward gap is rejected as nonexistent rather than silently normalized.

Intervals are half-open throughout. `[start, end)` means the instant `end` belongs to the next interval, so adjacent intervals neither overlap nor leave a gap of zero width. This is the invariant that makes union, intersection, and difference over the calendar exact.

## 8. Bottleneck definition

Bobbin Works uses the TOC definition verbatim. A resource is a bottleneck when its capacity is equal to or less than the demand placed on it.

Concretely, over one planning horizon:

- Available time per resource is the union of its shift intervals minus its downtime intervals, measured in minutes.
- Load per resource is the sum of demanded operation minutes in the same horizon.
- Demand utilization is load divided by available time. Actual utilization is scheduled work divided by available time and is report-only.
- The bottleneck is the resource with the highest demand utilization whose load meets or exceeds available time. Positive demand with zero available time has infinite demand utilization. Both ratios are undefined when available time is zero.
- The capacity-constraint resource is the drum, and its available minutes are the plant's constrained throughput.
- Exact integer cross-multiplication compares ratios. When two resources tie, the one with the larger excess demand wins, then the resource name. When none meets the threshold, the plant has protective capacity and the constraint is market demand.

The rope releases work only at the drum's rate, and buffer management colors each released order green, yellow, red, or black by its fraction of the time buffer consumed. The time buffer starts at half the current lead time.

## 9. Error handling

Validation lives at the boundary. Inside the system, types are trusted and logic is pure, per `boundary-discipline`.

- Overlapping intervals. Two intervals with the same owner state and resource must not overlap. A violation is a typed validation error at parse time.
- Unattributed event. A downtime or operation interval must be fully contained in an available shift interval of its resource. Otherwise it is rejected as unattributed, not silently assigned.
- Invalid zone. A site without an IANA zone, or with an unresolvable zone, is rejected at load.
- Nonexistent local time. A local time inside a spring-forward gap is rejected. A local time in a fall-back overlap is ambiguous; resolution always takes the first occurrence. The v1 input contract has no fold selector, so the second occurrence is unreachable through the CLI or the model.
- Non-positive duration. An interval where `end <= start` is rejected.
- Unknown reason code. A downtime event must reference an existing reason code in a planned or unplanned category.
- Idempotency. Reapplying the same event set yields the same calendar, the same available time, and the same bottleneck. State changes converge, per `make-operations-idempotent` intent even though that principle skill was not read this session.

Errors carry a machine-readable code, the offending interval, and the resource and zone that produced them. They never carry only a message string.

## 10. Exact worked acceptance example

This is the canonical fixture. The implementation must reproduce every number.

Inputs:

- Site zone `Europe/Berlin`. January has no daylight saving, so local time is UTC+1 throughout.
- Production date Monday 2026-01-05. DAY shift 08:00 to 16:00 local, 480 minutes.
- Resources: Mill (first operation), Drill, Assemble. Each has capacity 1, one job at a time.
- Downtime: Mill, planned, reason PM-01 in category Planned, 09:00 to 09:30 local, 30 minutes.
- Products route Mill then Drill then Assemble, with unit run times in minutes given as (Mill, Drill, Assemble) and demand in units.

| Product | Mill | Drill | Assemble | Demand |
| --- | --- | --- | --- | --- |
| A | 5 | 2 | 1 | 40 |
| B | 8 | 3 | 1 | 25 |
| C | 10 | 4 | 2 | 10 |

Step 1, available time. Mill is 480 minus 30, which is 450 minutes. Drill is 480. Assemble is 480.

Step 2, load. Mill is 40 times 5 plus 25 times 8 plus 10 times 10, which is 200 plus 200 plus 100, 500 minutes. Drill is 40 times 2 plus 25 times 3 plus 10 times 4, which is 80 plus 75 plus 40, 195 minutes. Assemble is 40 times 1 plus 25 times 1 plus 10 times 2, which is 40 plus 25 plus 20, 85 minutes.

Step 3, utilization. Mill is 500 over 450, 1.111, 111.1 percent. Drill is 195 over 480, 0.406, 40.6 percent. Assemble is 85 over 480, 0.177, 17.7 percent.

Step 4, bottleneck. Mill is the only resource whose load meets or exceeds available capacity. It is the drum, with 450 constrained minutes. The shortfall is 50 minutes, which is 5 units of C at 10 minutes each.

Step 5, drum schedule on Mill, sequence A then B then C.

- A starts 08:00 and needs 200 working minutes. It runs 08:00 to 09:00, pauses for the 09:00 to 09:30 downtime, resumes 09:30, and finishes 11:50.
- B starts 11:50 and needs 200 minutes, finishing 15:10.
- C runs 5 units at 10 minutes each, starting 15:10 and finishing 16:00 exactly.

Step 6, rope. The rope releases raw material for 40 A, 25 B, and 5 C only. It holds the remaining 5 C units for the next production date, 2026-01-06. Mill stays loaded for the full 450 available minutes, and no work-in-process piles up ahead of what the drum can consume.

Step 7, downstream fit. With unit transfer, each unit flows to the next resource immediately. Drill is faster than Mill on every product, and Assemble is faster than Drill. So 195 Drill minutes and 85 Assemble minutes both fit inside 480, and neither resource constrains. All 40 A, 25 B, and 5 C complete on 2026-01-05. 5 C remain deferred.

Second acceptance assertion, daylight saving. A NIGHT shift starting 22:00 local Saturday 2026-03-28 and ending 06:00 local Sunday in `Europe/Berlin` crosses the spring-forward transition on Sunday 29 March. It lasts 420 real minutes against a nominal 480, its production date is 2026-03-28, and every event in its interval attributes to that date.

Error handling assertions for the fixture:

- A second downtime on Mill overlapping 09:00 to 09:30 is rejected as overlapping.
- A downtime on Mill at 20:00, outside the DAY shift interval, is rejected as unattributed.
- A downtime at local time 02:15 on 2026-03-29 is rejected as a nonexistent local time.
- Removing `site.zone` and reloading is rejected before any computation runs.

## 11. Tradeoffs accepted

- We keep local wall-clock strings in the input and UTC instants in the resolved model. The site zone and production date support reconciliation without storing a fixed offset.
- We accept materializing shift instances ahead of time instead of computing boundaries on demand, in exchange for exact DST and midnight behavior and for a stable join target for events.
- We accept a derived bucket view rather than a native bucket store, in exchange for never having two representations of the same minutes to keep in sync.
- We accept the interval model being more complex than a bucket model, in exchange for correct arithmetic on the only cases that corrupt reports, DST and midnight crossings.

## 12. Open questions and risks

- The time buffer formula, half the current lead time, needs a real lead-time figure. Does Bobbin Works measure lead time itself or accept it as configuration in v1?
- The reason-code catalog. Which planned and unplanned categories ship as defaults, and how do sites extend them without forking?
- The rope is exact when the bottleneck is the first operation. When the bottleneck is a middle operation, the rope must offset release by upstream processing time plus the buffer. Does v1 accept that offset as configuration?
- Unit transfer is assumed in the acceptance example. Does v1 also support batch transfer, and does batch transfer change the downstream fit calculation?

## 13. Next implementation step

Implement the `Interval` type with half-open semantics, the `ShiftInstance` materializer driven by an IANA zone, and the calendar query that returns available minutes per resource, then validate it against the worked example in section 10 before building the bottleneck computation on top.

## 14. Sources read this session

Primary sources and standards:

- E. Goldratt and J. Cox, *The Goal: A Process of Ongoing Improvement*, bottleneck definition and DBR, via kb.feval.ca and the dinaeam.com PDF.
- E. Goldratt and R. Fox, *Drums, Buffers and Ropes*, DOI 10.4324/9780429333705-50.
- E. Goldratt, *Computerized shop floor scheduling*, DOI 10.1080/00207548808947875.
- SEMI E10, Specification for Definition and Measurement of Equipment Reliability, Availability, and Maintainability (RAM) and Utilization, semi.org store.
- SEMI E79, Specification for Definition and Measurement of Equipment Productivity, semi.org store and the SEMI draft 6579 background statement.
- ISA-95 / IEC 62264, Enterprise-Control System Integration, isa.org.

Open source implementations:

- frePPLe, frepple.com documentation and github.com/frePPLe/frepple, including discussion #685.
- Libre, github.com/Spruik/Libre.
- OpenMES, github.com/mes-open/openmes.
- FoaMES, github.com/CLR-Technologies-Inc/foames.
- DigitME2 oee_server, github.com/DigitME2/oee_server.
- EDMES, github.com/ulasdnz/edmes.
- Timefold Solver, timefold.ai and github.com/TimefoldAI/timefold-solver.

Time and shift data model references:

- "Time Zone Correct Scheduling Across Shifts and Sites", bluevioletapps.com.
- "Shift Calendar Data Model: Planned Production Time", fabrico.io.
- Sparkrock scheduling help, help.sparkrock.com.
- "Shift Attribution: Getting a Stop on the Right Shift", spall.cc.
- "Handling Shift Handovers Across Midnight and DST", iotsensordata.org.

## 15. Corrections after first review

The first public release was reviewed against the worked example and a set of
adversarial inputs. This section records the corrected semantics; where an
earlier section and this one disagree, this section wins.

**Demand vs actual utilization.** The bottleneck uses *demand* utilization
(load / available time) per the TOC definition, exactly as section 8 states.
*Actual* utilization (scheduled work / available time) is a report-only figure
that shows how much work the rope released, never a bottleneck input. When a
resource has no available time, both ratios are undefined and are reported as
`null` (JSON) / `n/a` (human), never zero. A resource with positive demand and
zero available time has infinite demand utilization and is the bottleneck; its
shortfall is its full demand. Section 8 now reads this way and the tie-break is
exact integer cross-multiplication, not floating point.

**Pause, completion, and the downstream tail.** Drum and downstream units may
pause across downtime or shift boundaries and resume in later segments. A drum
unit that cannot finish within the horizon is deferred whole, and its partial
segments are not released. The downstream timeline applies the same calendar
rules. A downstream unit that cannot finish within the horizon receives a
labeled tail that starts at the resource's final shift end, after all declared
downtime, and preserves precedence order, so no tail segment intersects
downtime. Tail duration construction and end arithmetic are checked; a duration
that overflows the representable time range is rejected with
`ArithmeticOverflow`. `tail` and `spillover_minutes` (the minutes of work
beyond the calendar) record the overrun. In the Berlin fixture, the final
Drill operation spills 4 minutes and the final Assemble operation spills 2
minutes past 16:00. Buffer colors use elapsed time from the first start to the
last finish, including pauses. `scheduled_minutes` counts working time without
pauses; the human report and the JSON report carry the same value, and
intra-unit pauses are displayed in both report sections. A 90-minute unit
crossing a 30-minute stop therefore has 90 working minutes and 120 elapsed
minutes.

**Minute totals.** Durations derive from exact instants. Totals truncate to
whole minutes at the aggregate, so a 30-minute downtime offset by 30 seconds
(09:00:30 to 09:30:30) removes exactly 30 minutes of available time rather than
29. Consumption is exact to the second: the input contract accepts
second-precision timestamps, so an available fragment's sub-minute remainder is
carried across a pause or shift boundary, including a resume mid-unit, instead
of being stranded at each boundary. Capacity and the schedule therefore sum the
same working durations, and a zero shortfall always means the work fits. The
`spillover_minutes` counter also truncates at the aggregate; a sub-minute
downstream overrun reports `tail: true` with exact segment instants while its
spillover counter reads zero.

**Boundary validation.** Unknown fields, duplicate resources, duplicate
production dates, duplicate reason codes, a partial or duplicated drum sequence,
a negative time buffer, and a reentrant route are rejected with a
machine-readable code. Order and demand accumulation reject overflow with
`ArithmeticOverflow`. Buffer comparisons use i128 intermediates.

**Deferred date.** When `recurring` is true, `next_production_date` is the
calendar day after the last production date, even on a weekend or holiday. This
nominal date does not prove that a future shift exists. Set `recurring` to
`false` to omit the date and schedule deferred work in a later invocation with
explicit production dates.

**Restart behavior.** The CLI persists no state. Separate invocations with the
same input produce the same report.

**MSRV.** The dependency set pulls `clap` 4.6, whose `edition = "2024"` requires
Rust 1.85, so the MSRV is 1.85 (verified with `cargo build --release --locked`
on Rust 1.85.0), not the earlier unverified 1.74 claim.

---

# Bobbin Works ADR-002: Sequence-Dependent Changeovers and Deterministic Line Balancing

- Status: Accepted
- Date: 2026-12-06
- Driver: Wave 1 feature request (changeover matrix + sewing-line balancing)
- Scope: extends the ADR-001 interval core; adds no dependency

## 1. Goal and problem

ADR-001 answers which resource is the bottleneck when load is pure run time.
Two real garment-floor facts change that answer:

1. Switching a resource from one style to another consumes setup time that
   depends on the *pair* of styles (a sequence-dependent changeover matrix).
   Setup is real demand on the resource and must occupy the same shift calendar
   and downtime intervals as run work, not a rounded scalar subtracted from a
   shift total.
2. Before a style reaches the floor, its operations must be assigned to sewing
   stations so the line meets a target daily output. That is the simple assembly
   line balancing problem (SALBP). The assignment must be deterministic,
   precedence-respecting, machine-compatible, and hand-verifiable.

This ADR fixes the changeover semantics, the balancing heuristic, their
invariants, and their failure handling. It preserves 100% backward compatibility:
an input without `changeovers` produces byte-identical output to ADR-001, and the
`balance` command is a new, separate surface.

## 2. Grounding: primary sources

- **W. B. Helgeson and D. P. Birnie, _Assembly line balancing using the ranked
  positional weight technique_**, Journal of Industrial Engineering 12(6),
  394–398, 1961. Defines the Ranked Positional Weight (RPW) heuristic: the
  positional weight of an operation is its own time plus the time of every
  operation that must follow it; operations are ranked by decreasing weight and
  assigned to the first station that fits. Informed the balancing algorithm and
  the positional-weight definition (a shared descendant counts once, not once
  per path).
- **A. Scholl and C. Becker, _State-of-the-art exact and heuristic solution
  procedures for simple assembly line balancing_**, European Journal of
  Operational Research 168(3), 666–693, 2006. DOI
  <https://doi.org/10.1016/j.ejor.2004.07.022>. Defines SALBP-1 (minimize the
  number of stations for a fixed cycle time) and SALBP-2 (minimize cycle time
  for a fixed station count), and surveys exact (branch-and-bound, ILP) versus
  heuristic procedures. Informed the decision to ship a deterministic heuristic
  (RPW) for v1 and to keep exact SALBP-1 optimization out of scope, consistent
  with ADR-001's exclusion of constraint-solver optimization.

Takt time is the standard lean ratio of available production time to customer
demand: `takt = available_shift_minutes / target_daily_output`. This models a
**single shift per day**: `available_shift_minutes` is the production time of
that one shift and `target_daily_output` is the number of units demanded within
it. For a multi-shift day, pass the total available minutes of all shifts as
`available_shift_minutes`, or set `takt_time_minutes` explicitly. The bottleneck
station is the one with the largest cycle time; line balance efficiency is
`sum(smv) / (stations * bottleneck_cycle_time)` and balance delay is its
complement. These are the textbook SALBP reporting quantities, used verbatim.

## 3. Changeover design options

### Option A: setup as a bucket scalar

Subtract `setup_minutes` from the shift's available scalar before scheduling.
Simple, but it loses placement: a setup that crosses a downtime interval or a
shift boundary cannot be split correctly, and the report cannot show when the
setup actually runs. This is the ADR-001 Design B fidelity limit applied to
setup.

### Option B: setup as an interval-consuming activity (chosen)

A setup is work like any other: it consumes the resource's available intervals
(shift union minus downtime) through the same `consume` engine, exact to the
second, pausing across downtime and shift boundaries and resuming in later
segments. Its segments are reported separately from run segments. This reuses
the single source of truth (the interval timeline) and inherits its exactness.

### Scope: drum only vs every resource (chosen: every resource)

The requirement is "when a resource transitions from product A to product B".
Setup is therefore consumed on the drum *and* on every downstream resource that
switches products. A resource sees the ordered products whose routes visit it,
in drum sequence order; each adjacent pair is one transition. The first product
on a resource needs no setup (nothing precedes it). A product that skips a
resource (its route does not visit it) creates no transition there.

### Load: setup counted in demand (chosen) vs report-only

Setup is real demand on the resource (TOC: capacity versus *demand placed upon
it*). The planning load is `run demand + setup demand`, and the bottleneck
comparison and both utilization ratios use that total. `demand_minutes` and
`scheduled_minutes` keep their ADR-001 meaning (run only); new
`setup_demand_minutes` and `scheduled_setup_minutes` fields report setup
separately. When no changeovers are present every setup field is zero and is
omitted from JSON, so output is byte-identical to ADR-001.

All load accounting is in exact integer seconds. Setup demand sums the raw
`setup_seconds` of every transition on a resource before any conversion;
bottleneck eligibility, shortfall, and both utilization ratios compare exact
second totals (run seconds + setup seconds versus available seconds). Minute
fields are display projections that truncate once at the aggregate, never per
transition or per operation: comparing truncated minutes would let 240 s of
demand against 255 s of availability (94.1%) compare as `4 >= 4` and falsely
select a feasible resource as a saturated bottleneck. The one exception is
`shortfall_minutes`, which rounds up from exact seconds so a sub-minute deficit
is never reported as zero. Scheduled setup seconds
likewise sum across all changeover events on a resource before the single
conversion to `scheduled_setup_minutes`.

## 4. Line-balancing design options

### Option A: exact SALBP-1 (branch-and-bound / ILP)

Minimizes the station count provably. NP-hard; requires a solver or exponential
search, adds a dependency or substantial complexity, and is not hand-verifiable
for a reviewer. ADR-001 already excludes constraint-solver optimization from v1.

### Option B: Ranked Positional Weight heuristic (chosen)

Constructive, deterministic, polynomial, dependency-free, and hand-traceable.
RPW does not guarantee the minimum station count (precedence and machine
compatibility can force more stations than `ceil(sum(smv)/takt)`); the output
reports both the theoretical minimum and the actual count so the gap is visible.
This matches the project's deterministic-scheduler discipline and the review
requirement that a reviewer reproduce the result independently.

### Machine compatibility rule

A station is one machine: all operations assigned to it share the
`machine_type` of its first operation. An operation may join a station only if
the machine matches, every predecessor sits in an earlier-or-same station
(station index is non-decreasing along precedence), and the exact takt capacity
holds. When no existing station qualifies, a new station opens.

### Exact arithmetic

SMV and shift lengths quantize to whole seconds at the boundary (the model's
resolution, as in ADR-001). The takt is kept as an exact rational
`numerator/denominator` seconds: a target-derived takt is `available_seconds /
target` unrounded; an explicit takt quantizes to whole seconds. Every capacity
comparison (`operation <= takt`, `station load + operation <= takt`) and the
theoretical-minimum ceiling use integer cross-multiplication, never
floating-point rounding. Reported minutes are exact rational values rendered as
`f64` for display only.

## 5. Decision

Bobbin Works consumes sequence-dependent setup as an interval activity on every
resource (Option B), counts it in demand, and reports it separately. It balances
lines with deterministic RPW (Option B), exact integer-second arithmetic, and a
one-machine-per-station compatibility rule. Both features are additive: no
existing field, command, or test changes meaning.

## 6. Invariants

- A setup consumes exactly its `setup_seconds` of available time, split across
  downtime and shift boundaries like run work; its in-shift segments never
  intersect downtime or occupy a non-shift gap.
- A downstream setup that cannot finish inside the resource's calendar receives
  a labeled tail starting at the resource's final shift end, exactly like a
  downstream run tail (precedence preserved, no tail segment intersects
  downtime). `in_shift_setup_seconds` and `spillover_setup_seconds` partition
  the setup exactly. Only the in-shift part counts toward
  `scheduled_setup_minutes` and actual utilization; post-shift spillover is
  reported (`tail`, `spillover_minutes`, `spillover_setup_seconds`), never
  silently counted as in-shift work. `setup_minutes` and the record's segments
  report total working setup time including the tail. A drum setup never tails:
  an incomplete drum setup defers the whole product and every later product
  (atomic, like an incomplete drum unit).
- Setup precedes the new product's first run on that resource; a downstream
  setup starts no earlier than the resource cursor and the preceding operation's
  finish (precedence preserved).
- `scheduled_minutes + scheduled_setup_minutes <= available_minutes` when
  shortfall is zero; the hand-traced fixture reconciles setup + run + downtime +
  shift gap to the full shift span exactly.
- Balance station index is non-decreasing along every precedence edge; a
  predecessor always ranks before its successors (its positional weight strictly
  exceeds theirs because SMV is positive).
- `sum(station idle) = stations * bottleneck_cycle - sum(smv)`; efficiency is in
  `[0, 1]`; balance delay is `100 * (1 - efficiency)`.
- Determinism: repeated invocations on unchanged input produce identical JSON
  (RPW tie-breaks: positional weight desc, then SMV desc, then id asc; bottleneck
  tie-break: lowest station number).

## 7. Failure handling

Validation lives at the boundary (ADR-001 discipline). New typed codes:

- `CyclicPrecedence`: the operation precedence graph has a cycle (including a
  self-predecessor). Detected by Kahn's algorithm; the message lists the
  involved operation ids in sorted order.
- `InfeasibleBalance`: an operation's SMV exceeds the takt (no station can
  complete it within one cycle), or the RPW heuristic assignment needs more
  stations than the given `station_count` (a heuristic requirement, not a
  proven mathematical lower bound).

Reused codes: `InvalidInput` (negative or non-finite setup/SMV/shift minutes,
unknown product reference in strict mode, unknown predecessor, duplicate
changeover pair or operation id, empty operations, both or neither of
target/takt, zero target/shift/station count, empty machine_type);
`ArithmeticOverflow` (a duration or demand sum exceeding the supported range).

A JSON float literal that overflows `f64` (e.g. `1e999`) is rejected by the
parser before resolution. A non-finite `f64` constructed programmatically is
rejected by the boundary's finite check. Changeover `strict` defaults to true
(unknown product references rejected); `strict: false` ignores entries with
unknown products so a shared matrix can cover more products than one input
orders.

## 8. Worked acceptance examples

### 8.1 Changeover spanning a shift boundary and downtime

`examples/changeover.json`, site zone UTC (local == UTC). Mill, EARLY
08:00–10:00 (120 min) and LATE 11:00–13:00 (120 min); downtime 09:00–09:30
(30 min); A 30 min × 1, B 60 min × 1; sequence A, B; changeover A→B 120 min.

Available = (120 − 30) + 120 = 210 min. Run demand = 90, setup demand = 120,
total load 210 = available → Mill is the bottleneck, shortfall 0.

Minute-by-minute:

| Interval | Activity | Minutes |
| --- | --- | --- |
| 08:00–08:30 | A run | 30 |
| 08:30–09:00 | setup A→B segment 1 | 30 |
| 09:00–09:30 | downtime pause | (30) |
| 09:30–10:00 | setup A→B segment 2 | 30 |
| 10:00–11:00 | shift-gap pause | (60) |
| 11:00–12:00 | setup A→B segment 3 | 60 |
| 12:00–13:00 | B run | 60 |

Setup = 30 + 30 + 60 = 120; run = 30 + 60 = 90; downtime 30 + gap 60. Reconcile:
120 + 90 + 30 + 60 = 300 = 08:00→13:00 span. Scheduled work (90 + 120) exactly
fills the 210 available minutes. Both units released, nothing deferred. The
setup record carries three segments and `setup_minutes: 120`, separate from the
run operations. `tests/changeover.rs::hand_traced_changeover_spans_downtime_and_shift_boundary`
asserts every instant.

### 8.2 Six-operation garment line balance

`examples/balance.json`, Dress-101, 480-min shift, 400 units/day → takt
480/400 = 1.2 min. Operations (id, SMV min, machine, predecessors):

| id | SMV | machine | preds |
| --- | --- | --- | --- |
| a | 0.6 | overlock | — |
| b | 1.0 | single-needle | a |
| c | 0.8 | overlock | a |
| d | 1.2 | overlock | b, c |
| e | 0.6 | single-needle | d |
| f | 0.4 | manual | e |

Total SMV = 4.6 min. Theoretical minimum stations = ceil(4.6 / 1.2) = 4.

Positional weights (own SMV + all transitive successors): a 4.6, b 3.2, c 3.0,
d 2.2, e 1.0, f 0.4. Rank: a, b, c, d, e, f. RPW first-fit (takt 1.2, one machine
per station, station index non-decreasing along precedence):

- a → S1 (overlock, 0.6).
- b: single-needle ≠ S1 → S2 (single-needle, 1.0).
- c: S1 overlock but 0.6 + 0.8 = 1.4 > 1.2; S2 wrong machine → S3 (overlock, 0.8).
- d: preds b@S2, c@S3 → station ≥ S3; S3 0.8 + 1.2 = 2.0 > 1.2 → S4 (overlock, 1.2).
- e: pred d@S4 → station ≥ S4; S4 wrong machine → S5 (single-needle, 0.6).
- f: pred e@S5 → station ≥ S5; S5 wrong machine → S6 (manual, 0.4).

| Station | Machine | Ops | Cycle | Idle |
| --- | --- | --- | --- | --- |
| S1 | overlock | a | 0.6 | 0.6 |
| S2 | single-needle | b | 1.0 | 0.2 |
| S3 | overlock | c | 0.8 | 0.4 |
| S4 | overlock | d | 1.2 | 0.0 |
| S5 | single-needle | e | 0.6 | 0.6 |
| S6 | manual | f | 0.4 | 0.8 |

Bottleneck S4 (cycle 1.2). Efficiency = 4.6 / (6 × 1.2) = 4.6 / 7.2 = 0.6389
(63.9%); balance delay 36.1%; idle sum 2.6 = 7.2 − 4.6. Theoretical max throughput
= 480 / 1.2 = 400 units/shift. Actual stations (6) exceed the theoretical minimum
(4) because precedence and machine compatibility fragment the line — the gap is
reported, not hidden. `tests/balance.rs::analytical_six_operation_garment_dag`
asserts every value.

## 9. Compatibility

- `ScheduleInput.changeovers` is optional (`#[serde(default)]`); absent → no
  setup, byte-identical output. `from_style`/`to_style` are serde aliases for
  `from_product`/`to_product` (the model's product is the garment style).
- New output fields (`setup_demand_minutes`, `scheduled_setup_minutes`,
  `ResourceTimeline.setups`) are skipped when zero/empty, so an unchanged
  schedule serializes exactly as before. Existing fields keep their meaning.
- `balance` is a new subcommand with its own input schema; it does not touch the
  schedule surface. No dependency, license, or MSRV change.

## 10. Tradeoffs accepted

- RPW is a heuristic, not optimal: we accept a possibly larger station count in
  exchange for determinism, no solver dependency, and hand-verifiability. The
  theoretical minimum is reported alongside so the gap is explicit.
- Setup quantizes fractional minutes to whole seconds at the boundary, matching
  the model's second resolution; minute counters truncate only at the aggregate.
- One machine type per station is a simplification of real mixed-machine
  stations; it is the conservative, deterministic rule for v1.

## 11. Sources read this session

- W. B. Helgeson and D. P. Birnie (1961), Journal of Industrial Engineering
  12(6), 394–398 (RPW technique and positional-weight definition).
- A. Scholl and C. Becker (2006), EJOR 168(3), 666–693, DOI
  10.1016/j.ejor.2004.07.022 (SALBP-1/2 taxonomy; exact vs heuristic procedures).
- ADR-001 (this file) for the interval timeline, TOC bottleneck definition, and
  boundary-validation discipline that both features extend.

---

# Bobbin Works ADR-003: Style Learning-Curve Ramp-Up, Operator Skill-Matrix Assignment, and SVG Gantt Export

- Status: Accepted
- Date: 2026-12-06
- Driver: Wave 2 feature request (learning curve + skill matrix + Gantt timeline)
- Scope: extends the ADR-001 interval core and the ADR-002 balance command; adds no dependency

## 1. Goal and problem

ADR-001 schedules nominal run time; ADR-002 adds sequence-dependent setup and
nominal line balancing. Three garment-floor facts are still missing:

1. A new style does not run at standard efficiency on its first days. Operators
   and machines ramp up over several production days, so a short style run costs
   more than its nominal work content. The scheduler must consume the *ramped*
   unit time and report the ramp loss, so a planner can see the true cost of
   short runs versus batching.
2. A balanced line is staffed by real operators with different skill levels per
   machine type. The achievable throughput depends on *who* works *which*
   station. The assignment must minimize the bottleneck effective cycle time,
   be deterministic, and fail loudly when a required machine type cannot be
   staffed.
3. A planner needs to *see* the schedule: every resource lane, the shift
   windows, downtime, changeover setup (including post-shift spillover), and the
   product run bars, in site local time, as a portable picture.

This ADR fixes the ramp-up day model, the operator assignment objective and
algorithm, the Gantt projection, their invariants, and their failure handling.
All three features are additive: an input without `learning_curve`, without
`operators`, and without `--svg` produces byte-identical output to ADR-002.

## 2. Grounding: primary sources

- **T. P. Wright, _Factors Affecting the Cost of Airplanes_**, Journal of the
  Aeronautical Sciences 3(4), 122–128, 1936. DOI
  <https://doi.org/10.2514/8.155>. The original learning-curve law: cumulative
  average labor per unit falls by a fixed percentage each time cumulative output
  doubles, the power law `Y = a X^b` with `b = ln(learning rate) / ln 2`. Informed
  the *continuous power-law* design option (Option B in section 3) that this ADR
  rejects in favor of a discrete daily profile, and the decision to treat the
  ramp as a per-day efficiency on the unit time rather than a cumulative-average
  cost curve.
- **H. W. Kuhn, _The Hungarian method for the assignment problem_**, Naval
  Research Logistics Quarterly 2(1–2), 83–97, 1955. DOI
  <https://doi.org/10.1002/nav.3800020109>. The polynomial-time one-to-one
  assignment algorithm built on König–Egerváry augmenting paths. Informed the
  bipartite-matching feasibility test used inside the operator assignment
  (section 4): a threshold admits a perfect matching exactly when every station
  can be staffed within it.
- **O. Gross, _The bottleneck assignment problem_**, RAND Paper P-1630, 1959;
  surveyed in R. Burkard, M. Dell'Amico, S. Martello, _Assignment Problems_
  (SIAM, 2009), ch. 6. Defines the *minimax* (linear bottleneck) assignment:
  minimize the largest assigned pair cost, not the sum. Informed the objective
  (minimize the bottleneck effective station cycle) and the threshold /
  binary-search-plus-matching algorithm that solves it exactly.
- **W. B. Helgeson and D. P. Birnie (1961)** and **A. Scholl and C. Becker
  (2006)** (ADR-002): the RPW station assignment is unchanged; the skill matrix
  staffs the stations RPW already produced, it does not re-balance them.
- **Henry L. Gantt, _Work, Wages, and Profits_ (1910)** and the bar-chart
  scheduling tradition it started: the Gantt chart is a time-scaled bar chart of
  activities per resource. Informed the SVG projection (section 5): one lane per
  resource, bars positioned by real instants, labelled in local wall clock.

## 3. Learning-curve design options

### Option A: discrete daily efficiency profile (chosen)

A style declares `daily_efficiency: [e1, e2, ...]`, each in `(0, 1]`. On ramp day
`d` the effective unit time is `ceil(base_seconds / e_d)`; the last entry
persists for every later day (`day 5+: 100%` in the request). The day counter is
per resource and per style run: it counts the distinct production dates on which
the resource has started a unit of the current style, begins at 1, and resets
when the resource switches to a different style. A unit is attributed to the
production date of the shift it *starts* in (ADR-001 shift attribution), so a
unit that pauses overnight keeps its start day's efficiency.

This is piecewise-constant, exact to the second, hand-traceable, and matches how
a garment floor actually plans a style ramp (a day-by-day efficiency table). The
efficiency quantizes to micro-units (`× 1e6`) at the boundary so the ceiling is
an exact integer division `ceil(base_seconds × 1e6 / micro)`, never a
floating-point division. `0 < efficiency <= 1` is validated loudly; a value that
rounds to zero micro-units is rejected.

### Option B: continuous Wright power-law

`effective_unit_time(X) = a X^b` over cumulative units `X`, the Wright (1936)
law. smoother and grounded in the airframe literature, but it requires
floating-point exponentiation (no exact integer ceiling), the cumulative-unit
index is ambiguous across a multi-resource route and across style resets, and a
reviewer cannot reproduce a unit's time by hand without a calculator. It also
models *cumulative average* cost, not the *marginal* day efficiency a planner
sets. Rejected for v1 on determinism, exactness, and hand-verifiability grounds;
the discrete profile is the conservative, auditable choice. The power law remains
a future option if a site supplies a fitted curve.

### Scope: every resource (chosen) vs drum only

The ramp applies to every resource on the style's route, each with its own day
counter, because each sewing line / machine ramps independently. The ramp report
aggregates nominal vs effective run seconds across all of a style's scheduled
unit-steps.

### Demand stays nominal (chosen) vs ramp-aware demand

`demand_minutes`, the bottleneck comparison, and `shortfall_minutes` keep their
ADR-001/002 meaning: nominal work content plus setup. The ramp is an *execution*
efficiency loss whose day distribution depends on the schedule itself, so it
cannot be pre-computed for demand without re-running the schedule (a circular
dependency). The schedule consumes the ramped seconds and reports the loss
(`ramp_loss_seconds`); when the ramp overruns the horizon the affected units
defer whole, exactly like a nominal overrun, and `actual_utilization` reflects
the real time spent. The ADR-001 "zero shortfall ⇒ work fits" invariant therefore
holds for nominal work content; with a curve, the ramp report and the deferred
batches surface the additional execution cost. This is a deliberate, documented
scope decision that keeps the change additive and backward compatible.

## 4. Operator skill-matrix design options

### Option A: greedy station-order assignment

Walk stations in order and give each the fastest available qualified operator.
Simple and deterministic, but not optimal: spending the fastest operator on an
early small station can leave a later large station with a slow operator and a
worse bottleneck. Rejected because the request asks to *minimize* the bottleneck
effective cycle, and a heuristic gap would be invisible.

### Option B: exact minimax threshold + matching (chosen)

The effective cycle of station `s` under operator `o` is the exact rational
`cycle_s / multiplier_o` (both quantized to micro-units; the common `1e6` factor
cancels in every comparison, so i128 cross-multiplication is exact and cannot
overflow). The objective is the linear bottleneck assignment (Gross 1959):
minimize the largest effective cycle over all stations.

Algorithm: collect every achievable effective cycle as a candidate threshold,
sort and deduplicate by exact rational equality, and binary-search the smallest
threshold that admits a perfect matching of stations to qualified operators
(Kuhn 1955 augmenting-path matching, adjacency in operator-id order). Feasibility
is monotone in the threshold, so binary search is valid. Among all optimal
assignments the lexicographically smallest by (station order, operator id) is
then constructed: station by station, take the lowest-id operator that still
admits a perfect matching of the remaining stations. This makes equal-effective
operators tie-break on the lower id, deterministically.

The station packing itself is the unchanged ADR-002 RPW assignment; the skill
matrix staffs those stations. `InfeasibleBalance` is raised when no threshold
admits a perfect matching — too few operators overall, or a machine type with
fewer skilled operators than stations needing it (the message names the cause).

### Reported effective metrics

- per station: `assigned_operator`, `operator_efficiency` (the multiplier),
  `effective_cycle_minutes = cycle / multiplier`;
- `effective_bottleneck_station` / `effective_bottleneck_cycle_time_minutes`
  (largest effective cycle, ties lowest station number);
- `effective_throughput_per_shift = available_shift_minutes /
  effective_bottleneck_cycle`;
- `effective_balance_efficiency = sum(effective_cycle) / (stations ×
  effective_bottleneck_cycle)`, a fraction in `[0, 1]` (the effective-cycle analog
  of the nominal balance efficiency, since `sum(nominal cycle) = sum(smv)`).

The nominal fields (`bottleneck_station`, `line_balance_efficiency`,
`theoretical_max_throughput_per_shift`, ...) are unchanged. A multiplier may
exceed 1 (faster than standard) or be below 1 (a trainee); it must be positive.

## 5. SVG Gantt design options

### Option A: a charting dependency

Pull a plotting crate. Adds a dependency and its license/provenance surface for
a picture that is a pure projection of data the scheduler already has. Rejected
per the zero-dependency discipline.

### Option B: self-contained string projection (chosen)

`gantt::svg(output, downtime)` formats a standalone SVG document: one lane per
resource (drum first, then downstream in name order), shift-window backgrounds,
downtime blocks, setup segments, and product run bars. Bars are positioned by
real UTC instants (exact elapsed time across DST) and labelled in the site zone;
a run or setup that tails past the final shift end is drawn lighter and dashed so
spillover is never mistaken for in-shift work. Products take a fixed palette in
first-appearance order; names are XML-escaped. The same input always produces
byte-identical SVG. The CLI `schedule --svg PATH` writes the file and still prints
the normal report; the renderer reads downtime from the resolved model (it is not
added to `ScheduleOutput`, which would change the JSON of existing inputs).

## 6. Decision

Bobbin Works consumes a discrete per-day learning-curve efficiency on every
resource (Option A), staffs the RPW stations with an exact minimax operator
assignment (Option B), and exports a dependency-free SVG Gantt projection
(Option B). All three are additive and backward compatible.

## 7. Invariants

- A ramped unit consumes exactly `ceil(base_seconds × 1e6 / micro_d)` seconds of
  available time, split across downtime and shift boundaries like nominal work;
  its in-shift segments never intersect downtime. The day `d` is the count of
  distinct production dates the resource has started the current style, reset on
  a style change; the last profile entry persists for later days.
- `ramp_loss_seconds = effective_run_seconds − nominal_run_seconds >= 0` per
  style (efficiency `<= 1` never speeds a unit up); a fully deferred style
  reports zero run time and zero loss. Only styles declaring a curve appear.
- Without a `learning_curve`, the nominal `consume` path is used unchanged, so
  the schedule is byte-identical to ADR-002.
- The operator assignment is a perfect matching: every station gets exactly one
  qualified operator, every operator staffs at most one station. The bottleneck
  effective cycle equals the smallest feasible threshold (optimal); the chosen
  assignment is the lexicographically smallest optimal one. Effective balance
  efficiency is in `[0, 1]`.
- Without `operators`, no effective field is emitted; the balance is
  byte-identical to ADR-002.
- The SVG is a deterministic, self-contained projection: no external reference,
  XML-escaped labels, one lane per resource, spillover distinguished. It changes
  no schedule number.
- Exact-second accounting throughout: i128 intermediates, guarded overflow, minute
  counters truncate only at the aggregate (ADR-001/002 discipline).

## 8. Failure handling

Validation lives at the boundary. Reused codes:

- `InvalidInput`: a learning-curve efficiency outside `(0, 1]`, non-finite, or
  rounding to zero micro-units; an empty `daily_efficiency`; an empty or
  duplicate operator id; an empty skill machine type; a non-positive or
  non-finite skill multiplier.
- `InfeasibleBalance`: the stations cannot all be staffed (too few operators, or
  a machine type without enough skilled operators). The message names the cause.
- `ArithmeticOverflow`: a ramped unit time or a ramp run-time aggregate exceeding
  the supported range; a skill multiplier exceeding the supported range.

A JSON float literal that overflows `f64` is rejected by the parser before
resolution, as in ADR-002.

## 9. Worked acceptance examples

### 9.1 Multi-day ramp with a style reset (`examples/learning_curve.json`)

Site UTC, one `Line`, DAY 08:00–16:00 (28800 s) on 2026-01-05..08. Tee base 8 min
(480 s), profile `[0.6, 0.8, 1.0]` → day seconds 800 / 600 / 480; quantity 90.
Polo base 480 s, profile `[0.5, 1.0]` → 960 / 480; quantity 30. Sequence Tee,
Polo; changeover Tee→Polo 16 min (960 s).

| Day | Style | Eff | s/unit | Units | Window |
| --- | --- | --- | --- | --- | --- |
| Jan 5 | Tee | 0.6 | 800 | 36 | 08:00–16:00 |
| Jan 6 | Tee | 0.8 | 600 | 48 | 08:00–16:00 |
| Jan 7 | Tee | 1.0 | 480 | 6 | 08:00–08:48 |
| Jan 7 | setup | — | 960 s | — | 08:48–09:04 |
| Jan 7 | Polo | 0.5 | 960 | 26 | 09:04–16:00 |
| Jan 8 | Polo | 1.0 | 480 | 4 | 08:00–08:32 |

Polo resets to day 1 on Jan 7 (its first unit is 960 s, not Tee's day-4 rate).
Nothing defers. Ramp loss, hand-summed:

- Tee nominal `90 × 480 = 43200` s; effective `36×800 + 48×600 + 6×480 = 60480` s;
  loss **17280 s**.
- Polo nominal `30 × 480 = 14400` s; effective `26×960 + 4×480 = 26880` s; loss
  **12480 s**.

Nominal demand 960 min + setup 16 min vs 1920 min available → no bottleneck
(protective capacity); actual utilization `1472/1920 = 76.7%` reflects the ramp.
`tests/learning_curve.rs::hand_traced_multi_day_ramp_and_reset` asserts every
instant and both ramp losses.

### 9.2 Skilled Dress-101 (`examples/balance_skilled.json`)

The ADR-002 six-operation balance (takt 1.2 min, nominal bottleneck S4 1.2 min,
efficiency 63.9%, throughput 400) plus operators anna (overlock 1.25), ben
(overlock 1.0), cara (overlock 0.8), dan (single-needle 1.5), eve (single-needle
1.0), fay (manual 1.0). Optimal assignment:

| Station | Machine | Cycle | Operator | Eff | Effective cycle |
| --- | --- | --- | --- | --- | --- |
| S1 | overlock | 0.6 | cara | 0.8 | 0.75 |
| S2 | single-needle | 1.0 | dan | 1.5 | 0.667 |
| S3 | overlock | 0.8 | ben | 1.0 | 0.8 |
| S4 | overlock | 1.2 | anna | 1.25 | 0.96 |
| S5 | single-needle | 0.6 | eve | 1.0 | 0.6 |
| S6 | manual | 0.4 | fay | 1.0 | 0.4 |

The fastest overlock operator (anna) takes the largest overlock station (S4), so
the effective bottleneck is `1.2 / 1.25 = 0.96` min — the lower bound, since no
operator is faster on overlock. Effective throughput `480 / 0.96 = 500` units;
effective balance efficiency `sum(effective) / (6 × 0.96) = 4.17667 / 5.76 =
72.5%`. `tests/skill_matrix.rs::hand_traced_skill_matrix_assignment` asserts every
value.

## 10. Compatibility

- `Product.learning_curve` is optional (`#[serde(default)]`); absent → nominal
  consume path, byte-identical schedule, no `ramp` block in JSON.
- `BalanceInput.operators` is optional; absent → no effective fields, the balance
  serializes exactly as ADR-002.
- `schedule --svg PATH` is an optional flag; without it the CLI is unchanged. The
  SVG renderer is a new module; `ScheduleOutput` gains only the skipped-when-empty
  `ramp` field, so an unchanged schedule serializes byte-identically (verified
  against `main` for `berlin.json`, `changeover.json`, and `balance.json`).
- No dependency, license, or MSRV change. New code uses only stable features
  available since Rust 1.82 (`is_none_or`) and 1.73 (`div_ceil`), within the
  documented 1.85 MSRV.

## 11. Tradeoffs accepted

- The discrete daily profile is a simplification of the continuous Wright law; we
  accept it for exactness, determinism, and hand-verifiability.
- Demand stays nominal; the ramp loss is reported separately rather than folded
  into the bottleneck load, because the day distribution is schedule-dependent.
  A planner reads the ramp report alongside shortfall.
- The minimax assignment is exact but exponential-free only because matching is
  polynomial; for very large station/operator counts the binary search runs
  `O(log candidates)` matchings, acceptable for line-sized inputs.
- The Gantt positions bars by real instants and labels in local time; across a
  DST transition the local labels jump while bar widths stay exact, which is the
  honest representation of elapsed time.

## 12. Sources read this session

- T. P. Wright (1936), Journal of the Aeronautical Sciences 3(4), 122–128, DOI
  10.2514/8.155 (learning-curve power law; the rejected continuous option).
- H. W. Kuhn (1955), Naval Research Logistics Quarterly 2(1–2), 83–97, DOI
  10.1002/nav.3800020109 (augmenting-path matching for the feasibility test).
- O. Gross (1959), RAND P-1630, and Burkard, Dell'Amico, Martello, _Assignment
  Problems_ (SIAM, 2009), ch. 6 (the bottleneck / minimax assignment objective
  and threshold algorithm).
- H. L. Gantt (1910), _Work, Wages, and Profits_ (the time-scaled bar chart).
- ADR-001 and ADR-002 (this file) for the interval timeline, exact-second
  accounting, RPW balancing, and boundary-validation discipline these features
  extend.

---

# Bobbin Works ADR-004: Progressive Transfer Bundles and Overtime Cost vs Late-Penalty Analysis

Status: accepted (Wave 3, v0.3.0). Extends ADR-001/002/003; all additions are
optional and backward compatible.

## 1. Goal and problem

Two planner questions remain after Wave 2:

1. **How does work move between stations?** The v1 timeline transfers units
   one at a time. A garment sewing line using the progressive bundle system
   (PBS) passes whole bundles of `B` garments downstream as soon as the bundle
   is complete at the upstream station. The model must capture the resulting
   makespan reduction and report the exact work-in-process (WIP) and lead-time
   consequences, without changing any legacy input's output.
2. **Is overtime worth it?** When an order is late, a planner can extend a
   resource's shift (at an hourly overtime cost) or pay the order's late
   penalty. The tool must compare both options with exact, verified numbers —
   not estimates — and say how much overtime is actually needed.

## 2. Grounding

- The progressive bundle system is the classic apparel-line material-handling
  model: an operator completes a bundle of `B` garments, the bundle moves to
  the next station's queue, and stations work bundles independently. WIP
  between stations is the bundle queue plus the bundles in work; lead time is
  release-to-completion elapsed time, including queueing.
- Goldratt & Cox, _The Goal_ (already grounded in ADR-001): the drum stays the
  capacity-constraint resource; transfer batching is a rope/downstream policy
  choice, not a change to the drum's constraint.
- ADR-001/002/003 (this file): half-open intervals, exact-second accounting,
  boundary validation, and the byte-identical-when-absent feature discipline.

## 3. Transfer-bundle design options

### Option A: the drum schedules whole bundles (rejected)

Running the drum itself in bundle operations would change drum timelines,
rope-release granularity, and buffer colors for batch orders, and would defer
partial bundles atomically. It also breaks the per-unit learning-curve day
semantics of ADR-003 on the drum. Rejected: the constraint's schedule should
not depend on a downstream transfer policy.

### Option B: per-unit drum, bundle downstream operations (chosen)

The drum keeps sewing unit by unit (its output is unchanged for every input).
Downstream, consecutive units of a style group into transfer batches of `B`
units (the final batch carries the remainder). A batch is **one operation** on
each subsequent route step: it starts when its last unit has finished upstream
and the resource is free, and consumes the sum of its units' seconds through
the same interval engine. This is the PBS hand-off exactly, keeps precedence
and zero overlap by construction, and reduces to the legacy unit-transfer
path when `B` is absent (or 1).

### Batch size on the order (chosen) vs on the product

Quantity lives on the order; the transfer policy is a property of how much is
ordered and how the line is run, not of the style. Duplicate orders of one
style merge quantities, so they must agree on the batch (both declare the same
size, or both omit it); a conflict is rejected.

### WIP interval: `[drum finish, final completion)` (chosen)

A unit enters WIP when it leaves the drum — even while it waits inside an
unfinished bundle — and leaves WIP when its bundle's last route operation
ends. The alternative (`[bundle transfer, completion)`) would hide the
bundle-formation queue, which is real WIP on a sewing line. Intervals are
half-open, so a unit completing exactly when another is released is never
counted twice; the peak is an exact event sweep (completions before releases
at equal instants), not a sampled maximum. Single-step routes have zero-width
WIP intervals and zero lead time. Deferred units never enter the flow.

### Learning curves: one ramp day per bundle (chosen)

A bundle is one operation with one start instant, so every unit in it consumes
the ramp day of that start (ADR-003's per-resource, per-style day counter,
advanced once per bundle operation). Per-unit days inside a bundle would
require splitting the operation, contradicting the bundle-as-one-operation
model. The ramp report sums `B × nominal` and the bundle's effective seconds,
so `ramp_loss_seconds` stays exact.

## 4. Overtime design options

### Option A: closed-form tardiness arithmetic (rejected)

Estimating completion shifts from added minutes ignores bottleneck switching
(an extension can move the CCR), deferral decisions, overnight pauses, and
tails. Any estimate could report a plan the scheduler does not actually
produce. Rejected: every reported number must be a scheduler consequence.

### Option B: exact re-scheduling search (chosen)

Each candidate extension vector is evaluated by cloning the resolved model,
appending the overtime fragments, and re-running `schedule`. The search is a
deterministic greedy ascent over `(resource, production date)` pairs: it tries
single-minute single-resource steps first (minimizing total tardiness seconds
first, total late penalty second; ties break on pair order), and when no single
minute improves the objective it probes larger single-pair steps and
synchronized same-date multi-resource steps (required when a balanced
multi-station line must extend multiple stations together), heuristically
narrowing any accepted jump by binary halving (which avoids gross overshoot
without claiming the earliest effective step when deferred-unit releases make
tardiness non-monotone). Once tardiness reaches zero or no probe improves the
objective, a coordinate-wise reduction pass drops minutes whose removal does
not worsen the objective, and a verification pass re-schedules every `−1
minute` reduction. `verified_minimal` certifies the coordinate-wise minimum:
removing any granted minute strictly worsens the objective or is infeasible.
This is a verified local minimum, **not** a global optimum over all extension
vectors; the claim is exactly as strong as the check.

### Extension model: per-(resource, date) fragments (chosen)

A shift instance can cover several resources, so widening the shared instance
would leak one resource's overtime into another's calendar (observed in
testing). Instead each grant appends a resource-specific overtime fragment
`[last shift end, last shift end + e)` for that production date; other
resources stay nominal. The per-day cap bounds each pair independently, so the
search grants minutes only where they help — a date whose work already fits is
never extended. Alternatives rejected: a uniform all-dates extension (charges
unused days) and widening shared instances (incorrect).

### Objective: tardiness first, cost reported (chosen)

The deliverable is the minimal extension that eliminates or reduces
tardiness; money decides afterwards. The search therefore minimizes tardiness
(penalty as tie-break), and the report computes overtime cost, penalty saved,
and `net_cost_delta = cost − saved` so the planner can reject a plan that is
technically effective but economically negative.

### Tardiness on released completions (chosen)

An order's completion is its last released unit's final operation end (tails
included). Deferred units have no completion instant inside the horizon;
imputing one (horizon end, next date, …) would fabricate a number. Their
quantity is reported beside the tardiness instead. Orders without `due_at`
carry no tardiness.

## 5. Decision

Bobbin Works models progressive bundle flow as per-unit drum plus bundle
downstream operations (Option B) with an exact half-open WIP/lead-time flow
summary, and analyzes overtime by deterministic exact re-scheduling search
(Option B) with per-(resource, date) overtime fragments and a verified
coordinate-wise minimality check. Both features are additive: absent fields
leave every Wave 1/2 input and output byte-identical.

## 6. Invariants

Transfer bundles:

- A bundle operation on step `k` starts at
  `max(resource cursor, bundle's step k−1 completion)`; for step 2 the
  upstream completion is the drum finish of the bundle's **last** unit.
  Operations and setups on one resource are pairwise half-open disjoint
  (zero overlap), including across styles and transfer policies.
- Conservation: for every style and every route step, the sum of `units` over
  its operations equals its released quantity; released + deferred = ordered.
- A bundle's seconds equal the sum of its units' seconds: `B × unit_min × 60`
  nominally, `B × ceil(base_seconds × 1e6 / micro_d)` with a curve (one ramp
  day per bundle). i128 intermediates; overflow is `ArithmeticOverflow`.
- WIP: unit `u` occupies `[drum_finish(u), final_completion(bundle(u)))`;
  `peak_wip_units` is the exact maximum of the count over the timeline
  (event sweep, completions before releases at equal instants);
  `lead_time(u) = completion − release >= 0`; averages divide the exact
  second totals; `makespan_seconds` spans first drum start to last completion.
- `flow` is present iff at least one order declares `transfer_batch_size`;
  `units` is serialized iff `> 1`. With no batches the JSON, human report,
  and SVG are byte-identical to Wave 2.

Overtime:

- Every scenario number (makespan, completion, tardiness, penalty) is computed
  from a real `schedule` run on the extended model; nothing is estimated.
- An extension fragment covers exactly one resource and one production date,
  starts at that resource's last nominal shift end of the date, and respects
  the per-day cap. Other resources' availability is unchanged.
- `tardiness = max(0, completion − due_at)` in exact seconds;
  `penalty = tardiness / 3600 × rate`; `overtime_cost = minutes / 60 × rate`;
  `penalty_saved = baseline − extended`; `net_cost_delta = cost − saved`.
- `verified_minimal` is true iff for every granted pair, the exact `−1 minute`
  re-schedule strictly worsens `(total_tardiness, total_penalty)` or fails.
- The search terminates: each accepted ascent iteration adds at least one minute
  (bounded by the summed caps); each accepted reduction step removes at least
  one minute. Deterministic tie-breaks make repeated runs byte-identical.
- All commands share input validation for `due_at`, `late_penalty_per_hour`,
  and `overtime` (so invalid syntax, non-existent local times, or conflicting
  duplicate-order due dates fail uniformly), while `schedule`, `capacity`, and
  `validate` ignore validated overtime/due-date fields for scheduling behavior
  so adding valid fields changes no existing output.
- Non-finite monetary products or sums (e.g. `1e308` hourly rates) fail with
  `ArithmeticOverflow` rather than serializing `null`.

## 7. Failure handling

Validation lives at the boundary (reused codes):

- `InvalidInput`: `transfer_batch_size` 0 or above the order quantity;
  conflicting batches or due dates on duplicate orders; a negative or
  non-finite `late_penalty_per_hour` / `overtime_cost_per_hour`; a negative
  `max_overtime_minutes_per_day`; unknown or duplicate overtime resources; a
  penalty without `due_at`; a malformed `due_at`.
- `NonexistentLocalTime`: a `due_at` inside a spring-forward gap.
- `ArithmeticOverflow`: a bundle run time, lead-time total, tardiness total,
  or overtime extension beyond the supported range.
- A JSON float literal that overflows `f64` (e.g. `1e999`) is rejected by the
  parser before resolution, as in ADR-002/003; non-finite values built through
  the Rust API are rejected by the `is_finite` boundary checks.
- An extension whose re-schedule is infeasible (e.g. `UnsupportedTimeline`
  after a bottleneck move) is skipped by the search, never reported as a plan.

## 8. Compatibility

- `Order.transfer_batch_size`, `Order.due_at`, `Order.late_penalty_per_hour`,
  and `ScheduleInput.overtime` are optional (`#[serde(default)]`); `Order`
  keeps `deny_unknown_fields`. Absent → byte-identical Wave 2 behavior.
- `OperationRecord` gains only the skipped-when-one `units` field;
  `ScheduleOutput` gains only the skipped-when-none `flow` field. Legacy JSON,
  human reports, and SVG output are unchanged (asserted by
  `tests/transfer_batch.rs` against `berlin.json`, `changeover.json`, and
  `learning_curve.json`, and by the unchanged Wave 1/2 suites).
- `overtime` is a new subcommand; existing subcommands are untouched.
- No dependency, license, or MSRV change.

## 9. Worked acceptance examples

### 9.1 Bundles of two (`examples/transfer_batch.json`)

Site UTC, DAY 08:00–16:00 on 2026-01-05, Tee: Sew 10 min → Finish 5 min,
quantity 6, `transfer_batch_size` 2. Drum unit `k` runs
`[08:00 + 10(k−1), 08:00 + 10k)`.

| Bundle | Units | Released | Finish | WIP intervals |
| --- | --- | --- | --- | --- |
| b1 | 1–2 | 08:20 | 08:20–08:30 | u1 [08:10,08:30), u2 [08:20,08:30) |
| b2 | 3–4 | 08:40 | 08:40–08:50 | u3 [08:30,08:50), u4 [08:40,08:50) |
| b3 | 5–6 | 09:00 | 09:00–09:10 | u5 [08:50,09:10), u6 [09:00,09:10) |

Peak WIP **2**; lead times 20/10/20/10/20/10 min → total **5400 s**, average
**900 s**; makespan **4200 s**. Full-lot transfer (`B = 6`): one Finish
operation 09:00–09:30, makespan **5400 s**, peak WIP **6**, lead total
**19800 s**. Unit transfer: last Finish end 09:05 (65 min). So
unit (65) < B=2 (70) < full lot (90) minutes.
`tests/transfer_batch.rs::hand_traced_two_unit_bundles` and
`smaller_batches_reduce_makespan_vs_full_lot` assert every instant.

### 9.2 Overtime worked example (`examples/overtime_plan.json`)

Site UTC, DAY 08:00–16:00 on 2026-01-05/06. A: Sew 20 min → Finish 60 min,
quantity 15, due Jan 6 12:20, penalty 40/h. Finish allowance: 120 min/day at
15/h. No bottleneck (Sew 300 < 960, Finish 900 < 960 available); drum Sew.

Baseline: all 15 units release Jan 5 (drum 08:00–13:00). Finish runs from
08:20; unit 8 splits 15:20–16:00 + Jan 6 08:00–08:20; units 9–15 follow on
Jan 6, last end **15:20**. Tardiness 3 h = **10800 s**, penalty **120.00**,
makespan **112800 s**.

Search: each Jan 5 Finish minute pulls the Jan 6 chain one minute earlier;
Jan 6 minutes never help (work ends inside the nominal shift). At the 120-min
cap: unit 10 splits 17:20–18:00 + Jan 6 08:00–08:20, last end **13:20**,
tardiness **3600 s**, penalty **40.00**, makespan **105600 s**. Verification:
119 minutes gives completion 13:21 (worse); Jan 6 stays ungranted.

Overtime 120 min = 2 h × 15 = **30.00**; penalty saved **80.00**;
`net_cost_delta` **−50.00**; `verified_minimal` true.
`tests/overtime.rs::hand_traced_worked_example` asserts every value.

### 9.3 Bundles plus overtime: stop at zero tardiness

The 9.2 input with `transfer_batch_size` 5 and due Jan 6 15:40. Bundles
(300 min each): b1 09:40–14:40; b2 splits 14:40–16:00 + Jan 6 08:00–11:40;
b3 runs Jan 6 11:40–16:00 plus a 40-min tail to **16:40** (60 min tardy,
penalty 40.00). 60 Jan 5 overtime minutes make b3 end Jan 6 **15:40** exactly
on time, so the search stops at **60 of the 120** capped minutes: cost 15.00,
saved 40.00, net **−25.00**.
`tests/overtime.rs::search_stops_at_zero_tardiness_before_the_cap` asserts it.

## 10. Tradeoffs accepted

- The overtime search is a verified coordinate-wise minimum, not a global
  optimum; a globally cheaper combination of extensions can exist. The
  guarantee is stated exactly and checked exactly, which a heuristic estimate
  could not offer.
- Search cost is `O(summed caps × pairs)` exact re-schedules; acceptable for
  plant-sized horizons, and the natural bound (one minute per iteration)
  guarantees termination. Pathological caps make it slow, never wrong.
- Granted minutes are paid even if work does not fill them (the shift was
  extended); the honest cost is reported rather than an idealized utilization-
  based cost.
- Bundle learning-curve days advance per bundle operation, not per unit; a
  style run in large bundles ramps its day counter more slowly downstream.
  This is the documented consequence of one-operation-one-start-day.
- Tardiness ignores deferred units (no completion instant exists); the
  deferred quantity is reported beside it so the planner sees the gap.

## 11. Sources read this session

- ADR-001, ADR-002, ADR-003 (this file): interval timeline, exact-second
  accounting, changeover and learning-curve semantics, boundary validation,
  and the byte-identical-when-absent discipline these features extend.
- Goldratt & Cox, _The Goal_ (grounded in ADR-001): drum-buffer-rope and the
  constraint definition the transfer policy must not disturb.
- The progressive bundle system as standard apparel-manufacturing practice
  (bundle hand-off, inter-station bundle queues, WIP and lead-time accounting).
