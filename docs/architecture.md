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
