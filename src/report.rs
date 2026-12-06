//! Human- and machine-readable reports.

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Tz;

use crate::schedule::ScheduleOutput;

fn zone_of(output: &ScheduleOutput) -> Tz {
    output.zone.parse().unwrap_or(chrono_tz::UTC)
}

/// Local wall clock in the site zone.
pub fn local(zone: &Tz, t: DateTime<Utc>) -> String {
    zone.from_utc_datetime(&t.naive_utc())
        .format("%Y-%m-%dT%H:%M:%S")
        .to_string()
}

/// Local time-of-day in the site zone.
pub fn local_time(zone: &Tz, t: DateTime<Utc>) -> String {
    zone.from_utc_datetime(&t.naive_utc())
        .format("%H:%M")
        .to_string()
}

fn pct(x: Option<f64>) -> String {
    match x {
        None => "n/a".to_string(),
        Some(v) => format!("{:.1}%", v * 100.0),
    }
}

/// Render a human-readable report.
pub fn human(output: &ScheduleOutput) -> String {
    let zone = zone_of(output);
    let mut s = String::new();
    s.push_str("Bobbin Works schedule\n");
    s.push_str(&format!("Site: {} ({})\n", output.site, output.zone));
    s.push_str(&format!(
        "Horizon: {}\n",
        output
            .production_dates
            .iter()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    ));
    s.push_str(&format!("Recurring: {}\n\n", output.recurring));

    s.push_str("Shifts\n");
    for sh in &output.shifts {
        let dst = if sh.crosses_dst {
            format!(
                " (DST: {} nominal -> {} real)",
                sh.nominal_minutes, sh.actual_minutes
            )
        } else {
            String::new()
        };
        s.push_str(&format!(
            "  {}  {}  {}-{}{}\n",
            sh.production_date,
            sh.pattern,
            local_time(&zone, sh.start),
            local_time(&zone, sh.end),
            dst
        ));
    }
    s.push('\n');

    s.push_str("Available time\n");
    for r in &output.capacity {
        s.push_str(&format!(
            "  {:12} {:>5} min\n",
            r.resource, r.available_minutes
        ));
    }
    s.push('\n');

    s.push_str("Load (demand)\n");
    for r in &output.capacity {
        s.push_str(&format!(
            "  {:12} {:>5} min\n",
            r.resource, r.demand_minutes
        ));
    }
    s.push('\n');

    let any_setup_demand = output.capacity.iter().any(|r| r.setup_demand_minutes > 0);
    if any_setup_demand {
        s.push_str("Setup (changeover demand)\n");
        for r in &output.capacity {
            s.push_str(&format!(
                "  {:12} {:>5} min\n",
                r.resource, r.setup_demand_minutes
            ));
        }
        s.push('\n');
    }

    if any_setup_demand {
        s.push_str("Utilization ((demand + setup) / available | actual / available)\n");
    } else {
        s.push_str("Utilization (demand / available | actual / available)\n");
    }
    for r in &output.capacity {
        let mark = if r.is_bottleneck {
            "  <-- bottleneck"
        } else {
            ""
        };
        s.push_str(&format!(
            "  {:12} {:>7}  |  {:>7}{}\n",
            r.resource,
            pct(r.demand_utilization),
            pct(r.actual_utilization),
            mark
        ));
    }
    s.push('\n');

    match &output.bottleneck {
        Some(b) => {
            s.push_str(&format!("Bottleneck: {}\n", b));
            s.push_str(&format!("Shortfall: {} min\n\n", output.shortfall_minutes));
        }
        None => {
            s.push_str("Bottleneck: none (protective capacity; market demand constrains)\n\n");
        }
    }

    s.push_str(&format!("Drum schedule ({})\n", output.drum.resource));
    // Summarize per product with pauses between operations.
    let mut i = 0;
    let ops = &output.drum.operations;
    while i < ops.len() {
        let product = ops[i].product.clone();
        let mut j = i;
        while j < ops.len() && ops[j].product == product {
            j += 1;
        }
        let group = &ops[i..j];
        let first = group[0].start;
        let last = group[group.len() - 1].end;
        // Pauses are the gaps between consecutive segments, so a stop that
        // splits one operation is displayed exactly like a stop between two.
        let mut pauses = Vec::new();
        let mut prev_end: Option<DateTime<Utc>> = None;
        for op in group {
            for seg in &op.segments {
                if let Some(pe) = prev_end {
                    if pe < seg.start {
                        pauses.push((pe, seg.start));
                    }
                }
                prev_end = Some(seg.end);
            }
        }
        let pause_str = if pauses.is_empty() {
            String::new()
        } else {
            format!(
                "  (pause {})",
                pauses
                    .iter()
                    .map(|(a, b)| format!("{}-{}", local_time(&zone, *a), local_time(&zone, *b)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        s.push_str(&format!(
            "  {} x{:>3}  {} -> {}{}\n",
            product,
            group.len(),
            local_time(&zone, first),
            local_time(&zone, last),
            pause_str
        ));
        i = j;
    }
    s.push('\n');

    // Changeovers (setup), listed per resource in consumption order. Only
    // rendered when setup was actually consumed.
    let mut all_setups: Vec<(&str, &crate::schedule::SetupRecord)> = Vec::new();
    for setup in &output.drum.setups {
        all_setups.push((output.drum.resource.as_str(), setup));
    }
    for t in &output.downstream {
        for setup in &t.setups {
            all_setups.push((t.resource.as_str(), setup));
        }
    }
    if !all_setups.is_empty() {
        s.push_str("Changeovers (setup)\n");
        for (resource, setup) in &all_setups {
            let mut pauses = Vec::new();
            let mut prev_end: Option<DateTime<Utc>> = None;
            for seg in &setup.segments {
                if let Some(pe) = prev_end {
                    if pe < seg.start {
                        pauses.push((pe, seg.start));
                    }
                }
                prev_end = Some(seg.end);
            }
            let pause_str = if pauses.is_empty() {
                String::new()
            } else {
                format!(
                    "  (pause {})",
                    pauses
                        .iter()
                        .map(|(a, b)| {
                            format!("{}-{}", local_time(&zone, *a), local_time(&zone, *b))
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            let tail_note = if setup.tail {
                format!("  ({} min past shift end)", setup.spillover_minutes)
            } else {
                String::new()
            };
            s.push_str(&format!(
                "  {:12} {} -> {}  {:>4} min  {} -> {}{}{}\n",
                resource,
                setup.from_product,
                setup.to_product,
                setup.setup_minutes,
                local_time(&zone, setup.start),
                local_time(&zone, setup.end),
                pause_str,
                tail_note
            ));
        }
        s.push('\n');
    }

    s.push_str("Rope release\n");
    for r in &output.released {
        s.push_str(&format!(
            "  {}  {:>3} units  {} ({} min elapsed)\n",
            r.product,
            r.quantity,
            r.buffer_color.as_str(),
            r.elapsed_minutes
        ));
    }
    s.push('\n');

    if output.deferred.is_empty() {
        s.push_str("Deferred: none\n\n");
    } else {
        s.push_str("Deferred\n");
        for d in &output.deferred {
            let target = match d.next_production_date {
                Some(date) => date.to_string(),
                None => "no eligible future shift".to_string(),
            };
            s.push_str(&format!(
                "  {}  {:>3} units  {} min  -> {}\n",
                d.product, d.quantity, d.minutes, target
            ));
        }
        s.push('\n');
    }

    if output.flow.is_some() {
        s.push_str("Downstream (unit / bundle transfer)\n");
    } else {
        s.push_str("Downstream (unit transfer)\n");
    }
    for t in &output.downstream {
        // Scheduled minutes come from the capacity table, the same value the
        // JSON report carries: working time without pauses. Summing elapsed
        // time per operation would count downtime and overnight pauses as work.
        let row = output.capacity.iter().find(|r| r.resource == t.resource);
        let avail = row.map(|r| r.available_minutes).unwrap_or(0);
        let demand = row.map(|r| r.demand_minutes).unwrap_or(0);
        let scheduled = row.map(|r| r.scheduled_minutes).unwrap_or(0);
        let scheduled_setup = row.map(|r| r.scheduled_setup_minutes).unwrap_or(0);
        let fits_demand = demand + row.map(|r| r.setup_demand_minutes).unwrap_or(0) <= avail;
        let fit = if fits_demand {
            "fits (not a constraint)"
        } else {
            "constrained"
        };
        let setup_note = if scheduled_setup > 0 {
            format!("  setup {:>3} min", scheduled_setup)
        } else {
            String::new()
        };
        let tail = t.operations.iter().filter(|o| o.tail).count();
        let tail_note = if tail > 0 {
            format!("  ({} op(s) extend past shift end)", tail)
        } else {
            String::new()
        };
        let paused = t.operations.iter().filter(|o| o.segments.len() > 1).count();
        let paused_note = if paused > 0 {
            format!("  ({} op(s) paused)", paused)
        } else {
            String::new()
        };
        s.push_str(&format!(
            "  {:12} demand {:>5} min  scheduled {:>5} min{}  available {:>5} min  {}{}{}\n",
            t.resource, demand, scheduled, setup_note, avail, fit, tail_note, paused_note
        ));
    }
    s.push('\n');

    // Learning-curve ramp-up cost per style (only when a curve is declared).
    if !output.ramp.is_empty() {
        s.push_str("Learning-curve ramp-up (nominal vs effective run time)\n");
        for r in &output.ramp {
            s.push_str(&format!(
                "  {:12} nominal {:>7} s  effective {:>7} s  ramp loss {:>7} s\n",
                r.product, r.nominal_run_seconds, r.effective_run_seconds, r.ramp_loss_seconds
            ));
        }
        s.push('\n');
    }

    // Progressive-bundle flow (only when an order declares a transfer batch).
    if let Some(flow) = &output.flow {
        s.push_str("Progressive bundle flow\n");
        for p in &flow.products {
            s.push_str(&format!(
                "  {:12} batch {:>3}  {:>4} units  peak WIP {:>4}  avg lead {:>9.1} s\n",
                p.product,
                p.transfer_batch_size,
                p.units,
                p.peak_wip_units,
                p.average_lead_time_seconds
            ));
        }
        s.push_str(&format!(
            "  Peak WIP: {} units   Average lead time: {:.1} s   Makespan: {} s\n\n",
            flow.peak_wip_units, flow.average_lead_time_seconds, flow.makespan_seconds
        ));
    }

    s.push_str(&format!("Time buffer: {} min\n", output.buffer_minutes));

    s
}

/// Render the machine-readable JSON report.
pub fn json(output: &ScheduleOutput) -> String {
    serde_json::to_string_pretty(output).expect("serialization cannot fail for owned data")
}

/// Render a human-readable line-balance report.
pub fn balance_human(output: &crate::balance::BalanceOutput) -> String {
    let mut s = String::new();
    s.push_str("Bobbin Works line balance\n");
    if let Some(style) = &output.style {
        s.push_str(&format!("Style: {}\n", style));
    }
    match output.target_daily_output {
        Some(target) => s.push_str(&format!(
            "Shift: {} min    Target: {} units/day\n",
            output.available_shift_minutes, target
        )),
        None => s.push_str(&format!(
            "Shift: {} min    Takt: explicit\n",
            output.available_shift_minutes
        )),
    }
    s.push_str(&format!("Takt time: {:.3} min\n", output.takt_time_minutes));
    s.push_str(&format!("Total SMV: {:.3} min\n", output.total_smv_minutes));
    s.push_str(&format!(
        "Theoretical minimum stations: {}\n",
        output.theoretical_min_stations
    ));
    s.push_str(&format!("Stations used: {}\n\n", output.station_count));

    let skilled = output
        .stations
        .iter()
        .any(|st| st.assigned_operator.is_some());
    if skilled {
        s.push_str("  Station  Machine          Cycle (min)  Idle (min)  Operator     Eff    Eff cycle (min)  Operations\n");
    } else {
        s.push_str("  Station  Machine          Cycle (min)  Idle (min)  Operations\n");
    }
    for st in &output.stations {
        if skilled {
            s.push_str(&format!(
                "  {:7}  {:15}  {:>11.3}  {:>10.3}  {:11}  {:>5.2}  {:>15.3}  {}\n",
                st.id,
                st.machine_type,
                st.cycle_time_minutes,
                st.idle_time_minutes,
                st.assigned_operator.as_deref().unwrap_or("-"),
                st.operator_efficiency.unwrap_or(0.0),
                st.effective_cycle_minutes.unwrap_or(0.0),
                st.operations.join(", ")
            ));
        } else {
            s.push_str(&format!(
                "  {:7}  {:15}  {:>11.3}  {:>10.3}  {}\n",
                st.id,
                st.machine_type,
                st.cycle_time_minutes,
                st.idle_time_minutes,
                st.operations.join(", ")
            ));
        }
    }
    s.push('\n');

    s.push_str(&format!(
        "Bottleneck station: {} (cycle {:.3} min)\n",
        output.bottleneck_station, output.bottleneck_cycle_time_minutes
    ));
    s.push_str(&format!(
        "Line balance efficiency: {:.1}%\n",
        output.line_balance_efficiency * 100.0
    ));
    s.push_str(&format!(
        "Balance delay: {:.1}%\n",
        output.balance_delay_percent
    ));
    s.push_str(&format!(
        "Theoretical max throughput: {:.1} units per {} min shift\n",
        output.theoretical_max_throughput_per_shift, output.available_shift_minutes
    ));

    if skilled {
        s.push('\n');
        s.push_str("Operator skill matrix (effective line)\n");
        if let (Some(bn), Some(cycle)) = (
            &output.effective_bottleneck_station,
            output.effective_bottleneck_cycle_time_minutes,
        ) {
            s.push_str(&format!(
                "  Effective bottleneck station: {} (cycle {:.3} min)\n",
                bn, cycle
            ));
        }
        if let Some(t) = output.effective_throughput_per_shift {
            s.push_str(&format!(
                "  Effective throughput: {:.1} units per {} min shift\n",
                t, output.available_shift_minutes
            ));
        }
        if let Some(e) = output.effective_balance_efficiency {
            s.push_str(&format!(
                "  Effective balance efficiency: {:.1}%\n",
                e * 100.0
            ));
        }
    }

    s
}

/// Render the machine-readable JSON line-balance report.
pub fn balance_json(output: &crate::balance::BalanceOutput) -> String {
    serde_json::to_string_pretty(output).expect("serialization cannot fail for owned data")
}

fn hms(seconds: i64) -> String {
    format!(
        "{}h {:02}m {:02}s",
        seconds / 3600,
        (seconds % 3600) / 60,
        seconds % 60
    )
}

fn overtime_scenario_lines(
    zone: &Tz,
    scenario: &crate::overtime::OvertimeScenario,
    s: &mut String,
) {
    s.push_str(&format!("  Makespan: {} s\n", scenario.makespan_seconds));
    for o in &scenario.orders {
        let due = o
            .due_at
            .map(|t| local(zone, t))
            .unwrap_or_else(|| "-".to_string());
        let completion = o
            .completion
            .map(|t| local(zone, t))
            .unwrap_or_else(|| "-".to_string());
        let tardiness = o
            .tardiness_seconds
            .map(hms)
            .unwrap_or_else(|| "-".to_string());
        let penalty = o
            .late_penalty
            .map(|p| format!("{:.2}", p))
            .unwrap_or_else(|| "-".to_string());
        let deferred = if o.deferred_quantity > 0 {
            format!("  ({} deferred)", o.deferred_quantity)
        } else {
            String::new()
        };
        s.push_str(&format!(
            "  {:12} due {}  completion {}  tardiness {}  penalty {}{}\n",
            o.product, due, completion, tardiness, penalty, deferred
        ));
    }
    s.push_str(&format!(
        "  Total tardiness: {} s   Total late penalty: {:.2}\n",
        scenario.total_tardiness_seconds, scenario.total_late_penalty
    ));
}

/// Render a human-readable overtime plan.
pub fn overtime_human(plan: &crate::overtime::OvertimePlan) -> String {
    let zone = zone_of_schedule(&plan.zone);
    let mut s = String::new();
    s.push_str("Bobbin Works overtime plan\n");
    s.push_str(&format!("Site: {} ({})\n\n", plan.site, plan.zone));

    s.push_str("Baseline (zero overtime)\n");
    overtime_scenario_lines(&zone, &plan.baseline, &mut s);
    s.push('\n');

    s.push_str("Extended plan\n");
    let any_extension = plan.overtime.iter().any(|r| !r.extensions.is_empty());
    if any_extension {
        s.push_str("  Overtime extensions (last shift of the date)\n");
        for r in &plan.overtime {
            for e in &r.extensions {
                s.push_str(&format!(
                    "    {:12} {}  +{} min\n",
                    e.resource, e.production_date, e.minutes
                ));
            }
        }
    } else {
        s.push_str("  Overtime extensions: none\n");
    }
    overtime_scenario_lines(&zone, &plan.extended, &mut s);
    s.push('\n');

    s.push_str(&format!(
        "Overtime: {} min ({:.2} h)   Overtime cost: {:.2}\n",
        plan.total_overtime_minutes,
        plan.total_overtime_minutes as f64 / 60.0,
        plan.total_overtime_cost
    ));
    s.push_str(&format!("Penalty saved: {:.2}\n", plan.penalty_saved));
    s.push_str(&format!(
        "Net cost delta: {:.2} (overtime cost minus penalty saved)\n",
        plan.net_cost_delta
    ));
    s.push_str(&format!(
        "Verified coordinate-wise minimal: {}\n",
        if plan.verified_minimal { "yes" } else { "no" }
    ));
    s
}

fn zone_of_schedule(zone: &str) -> Tz {
    zone.parse().unwrap_or(chrono_tz::UTC)
}

/// Render the machine-readable JSON overtime plan.
pub fn overtime_json(plan: &crate::overtime::OvertimePlan) -> String {
    serde_json::to_string_pretty(plan).expect("serialization cannot fail for owned data")
}
