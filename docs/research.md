# Research and sources

This file records the research that shaped Bobbin Works and, for each source, the
decision it informed. The architecture decision record
([`architecture.md`](architecture.md), ADR-001) is the canonical statement;
this document maps its grounding to primary sources with resolvable links.

## Bottleneck and scheduling discipline

The bottleneck definition and the Drum-Buffer-Rope discipline come from the
Theory of Constraints.

- **Eliyahu M. Goldratt and Jeff Cox, _The Goal: A Process of Ongoing
  Improvement_** — defines a bottleneck as "a resource whose capacity is equal
  to or less than the demand placed upon it". Informed the exact bottleneck
  definition Bobbin Works uses verbatim, and the buffer-management priority colors
  (green / yellow / red / black).
- **Eliyahu M. Goldratt and Robert E. Fox, _Drums, Buffers and Ropes_**, in
  *The Theory of Constraints and its Implications for Management and Accounting*.
  DOI: <https://doi.org/10.4324/9780429333705-50>. Informed the drum (the
  capacity-constraint resource sets the pace), the time buffer in front of it,
  and the rope (release work only at the drum's rate).
- **Eliyahu M. Goldratt, _Computerized shop floor scheduling_**,
  *International Journal of Production Research*.
  DOI: <https://doi.org/10.1080/00207548808947875>. Records the same mechanism in
  the OPT implementation; informed the deterministic (non-optimizing) scheduler.

## Equipment states and downtime vocabulary

- **SEMI E10, _Specification for Definition and Measurement of Equipment
  Reliability, Availability, and Maintainability (RAM) and Utilization_**,
  <https://www.semi.org/en/products-services/standards>. Defines the six
  mutually exclusive equipment states (productive, standby, engineering,
  scheduled downtime, unscheduled downtime, nonscheduled). Informed the
  planned/unplanned downtime categories and the available-time definition.
- **SEMI E79, _Specification for Definition and Measurement of Equipment
  Productivity_**, <https://www.semi.org/en/products-services/standards>.
  Builds OEE on E10 as availability × operational × rate × quality efficiency.
  Informed the decision to use only the availability slice and to keep OEE out
  of v1 scope.

## Automation hierarchy

- **ISA-95 / IEC 62264, _Enterprise-Control System Integration_**,
  <https://www.isa.org/standards-and-publications/isa-standards/isa-95-resource-page>.
  Places manufacturing operations management (level 3) between ERP (level 4) and
  process control (levels 0–2). Informed the scope decision that Bobbin Works is a
  level-3 scheduler that treats levels 0–2 as input sources, never as things it
  implements.

## Similar open-source implementations

These were read as references, not copied. Each informed a scope or design
boundary.

- **frePPLe** — <https://frepple.com> and <https://github.com/frePPLe/frepple>.
  Calendar-and-capacity reference; its bucket model and discussion
  [#685](https://github.com/frePPLe/frepple/discussions/685) (an efficiency
  change inside a long operation applies only at the operation's start) informed
  the rejection of bucket capacity in favor of an interval timeline (ADR-001
  Design A vs Design B).
- **Libre (Spruik)** — <https://github.com/Spruik/Libre>. MES on Grafana /
  InfluxDB / Postgres; informed the decision to keep telemetry ingestion out of
  v1.
- **OpenMES** — <https://github.com/mes-open/openmes>. ISA-95-aligned MES;
  informed the level-3 boundary.
- **FoaMES** — <https://github.com/CLR-Technologies-Inc/foames>. Frappe MES with
  a shift-pattern model; informed the shift-pattern-as-template model.
- **DigitME2 `oee_server`** — <https://github.com/DigitME2/oee_server>. Its
  machine state-change API rejecting an up-machine-with-no-job (HTTP 409)
  informed the unattributed-event validation.
- **EDMES** — <https://github.com/ulasdnz/edmes>. Microservice MES with an OEE
  service; informed the decision that OEE is a downstream consumer, not part of
  the v1 core.
- **Timefold Solver** — <https://timefold.ai> and
  <https://github.com/TimefoldAI/timefold-solver>. Proves the roster/constraint
  side; informed the decision that the constraint solver is an integration point,
  not the v1 core.

## Time-zone and shift-instance semantics

The recurring guidance across published shift-calendar data models is to store
the instant in a universal reference, store the IANA zone of the site (not an
offset), store the offset in effect at write time, store the local wall-clock
string for reconciliation, and materialize shift boundaries as instants rather
than recomputing them from a repeating local-time pattern.

- **"Time Zone Correct Scheduling Across Shifts and Sites"** —
  <https://bluevioletapps.com> (scheduling time-zone guidance).
- **"Shift Calendar Data Model: Planned Production Time"** —
  <https://fabrico.io> (shift calendar data model).
- **Sparkrock scheduling help** — <https://help.sparkrock.com> (shift calendar
  semantics).
- **"Shift Attribution: Getting a Stop on the Right Shift"** —
  <https://spall.cc> (attributing events to the shift whose production date owns
  them).
- **"Handling Shift Handovers Across Midnight and DST"** —
  <https://iotsensordata.org> (midnight and DST handovers).

These informed the storage rules in ADR-001 section 7: a night shift's production
date is the local date of its start; spring-forward shortens a nominal 8-hour
night shift to 7 real hours and fall-back lengthens it to 9.

## Verification note

DOI links resolve through <https://doi.org>; standard documents are sold by
their issuing bodies (SEMI, ISA) at the linked storefronts. No claim above goes
beyond what the architecture decision record already relies on; the worked
acceptance example in ADR-001 section 10 is reproduced by the test suite
(`tests/berlin.rs`).
